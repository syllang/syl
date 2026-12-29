use super::summary::CellSummaryCollector;
use crate::{
    CompileError, DriverError,
    driver::place::{
        DriverExpr, DriverObjectTable, DriverPlace, DriverPlaceError, DriverPlaceResolver,
    },
    driver::{
        CreateFact, CreateKind, DriveEffect, DriveFact, DriverCellSummary, DriverFacts, ReadFact,
    },
    eir::{EirDesign, EirDriveKind, EirGuard, EirInstance, EirItem, EirObjectKind},
};
use std::collections::BTreeMap;
use syl_sema::{OpaqueItemKind, OpaqueSummaryTable};
use syl_span::SourceId;

#[non_exhaustive]
pub(crate) struct DriverFactsCollector<'a> {
    eir: &'a EirDesign,
    opaque_summaries: &'a OpaqueSummaryTable,
    objects: DriverObjectTable,
    drives: Vec<DriveFact>,
    reads: Vec<ReadFact>,
    creates: Vec<CreateFact>,
    errors: Vec<CompileError>,
}

impl<'a> DriverFactsCollector<'a> {
    pub(crate) fn new(eir: &'a EirDesign, opaque_summaries: &'a OpaqueSummaryTable) -> Self {
        Self {
            eir,
            opaque_summaries,
            objects: DriverObjectTable::new(),
            drives: Vec::new(),
            reads: Vec::new(),
            creates: Vec::new(),
            errors: Vec::new(),
        }
    }

    pub(crate) fn collect(mut self) -> Result<DriverFacts, Vec<CompileError>> {
        self.index_ports();
        self.collect_creates();
        self.collect_drive_facts();
        self.collect_read_facts();
        if !self.errors.is_empty() {
            return Err(self.errors);
        }
        let mut cell_summaries =
            CellSummaryCollector::new(&self.drives, &self.reads, &self.creates)
                .collect()
                .finish();
        cell_summaries.extend(self.collect_source_instance_summaries());
        Ok(DriverFacts::new(
            self.objects,
            self.drives,
            self.reads,
            self.creates,
            cell_summaries,
        ))
    }

    fn index_ports(&mut self) {
        self.objects = DriverObjectTable::new();
        for module in self.eir.modules() {
            self.objects.index_choices(module);
            for param in module.params().iter().filter(|param| !param.is_bool) {
                self.objects.mark_parameter(module.name(), param.name());
            }
            for port in module.ports() {
                let id = self.objects.intern_with_bound(
                    module.name(),
                    port.name(),
                    port.width_bound(),
                    &EirGuard::root(),
                );
                self.objects.record_layout(
                    id,
                    port.source_name.as_deref().unwrap_or(port.name()),
                    port.origin(),
                );
            }
        }
    }

    fn collect_creates(&mut self) {
        for object in self.eir.objects() {
            let kind = match object.kind() {
                EirObjectKind::Memory => CreateKind::Memory,
                EirObjectKind::Signal => CreateKind::Signal,
                EirObjectKind::Storage => CreateKind::Storage,
            };
            let object_id = self.objects.intern_with_bound(
                object.module(),
                object.name(),
                object.width_bound(),
                object.guard(),
            );
            self.objects.record_layout(
                object_id,
                object.origin().field.as_deref().unwrap_or(object.name()),
                object.origin(),
            );
            if matches!(kind, CreateKind::Memory) {
                self.objects.mark_memory(object_id);
            }
            self.creates.push(CreateFact::new(
                object.module(),
                object.name(),
                object_id,
                kind,
                object.activity(),
                object.guard().clone(),
                object.origin().clone(),
            ));
        }
    }

    fn collect_drive_facts(&mut self) {
        for drive in self.eir.drives() {
            let target = match self
                .place_resolver(drive.module(), drive.guard())
                .resolve_place(drive.target_place())
            {
                Ok(target) => target,
                Err(error) => {
                    self.errors
                        .push(self.place_error(error, drive.origin().span()));
                    continue;
                }
            };
            let (target, effect) = match drive.kind() {
                EirDriveKind::Continuous => (target, DriveEffect::Continuous),
                EirDriveKind::Next => {
                    let storage_target = target;
                    let next_target = DriverPlace::Expr(DriverExpr::Ident(format!(
                        "{}.next",
                        storage_target.display()
                    )));
                    (
                        next_target,
                        DriveEffect::Next {
                            storage_target: Box::new(storage_target),
                        },
                    )
                }
            };
            self.drives.push(DriveFact::new(
                drive.module(),
                target,
                effect,
                drive.output_port(),
                drive.value().cloned(),
                drive.guard().clone(),
                drive.origin().clone(),
            ));
        }
    }

    fn collect_read_facts(&mut self) {
        for read in self.eir.reads() {
            let source = match self
                .place_resolver(read.module(), read.guard())
                .resolve_place(read.source_place())
            {
                Ok(source) => source,
                Err(error) => {
                    self.errors
                        .push(self.place_error(error, read.origin().span()));
                    continue;
                }
            };
            self.reads.push(ReadFact::new(
                read.module(),
                source,
                read.guard().clone(),
                read.origin().clone(),
            ));
        }
    }

    fn place_resolver<'module, 'objects>(
        &'objects self,
        module: &'module str,
        scope: &'module EirGuard,
    ) -> DriverPlaceResolver<'module, 'objects> {
        DriverPlaceResolver::new(module, scope, &self.objects)
    }

    fn place_error(&self, error: DriverPlaceError, span: syl_span::Span) -> CompileError {
        let kind = match error {
            DriverPlaceError::UnsupportedExpr => DriverError::UnsupportedHardwareValueExpression,
            DriverPlaceError::UnknownObject { module, name } => {
                DriverError::UnknownHardwareObject { module, name }
            }
        };
        CompileError::driver_error(kind, span)
    }

    fn collect_source_instance_summaries(&self) -> Vec<DriverCellSummary> {
        let mut summaries = BTreeMap::new();
        for module in self.eir.modules() {
            self.collect_source_instance_summaries_from_items(module.items(), &mut summaries);
        }
        for drive in &self.drives {
            if let Some(summary) =
                summaries.get_mut(&DriverSummaryOriginKey::from_origin(drive.origin()))
            {
                summary.add_drive(drive.target_place().clone());
            }
        }
        for read in &self.reads {
            if let Some(summary) =
                summaries.get_mut(&DriverSummaryOriginKey::from_origin(read.origin()))
            {
                summary.add_read(read.source_place().clone());
            }
        }
        summaries.into_values().collect()
    }

    fn collect_source_instance_summaries_from_items(
        &self,
        items: &[EirItem],
        summaries: &mut BTreeMap<DriverSummaryOriginKey, DriverCellSummary>,
    ) {
        for item in items {
            match item {
                EirItem::CellExpansion(expansion) => {
                    self.collect_source_instance_summaries_from_items(expansion.items(), summaries);
                }
                EirItem::Instance(instance) => {
                    self.insert_source_instance_summary(instance, summaries);
                }
                EirItem::SymbolicStaticIf {
                    then_items,
                    else_items,
                    ..
                } => {
                    self.collect_source_instance_summaries_from_items(then_items, summaries);
                    self.collect_source_instance_summaries_from_items(else_items, summaries);
                }
                EirItem::SymbolicStaticFor { items, .. } => {
                    self.collect_source_instance_summaries_from_items(items, summaries);
                }
                _ => {}
            }
        }
    }

    fn insert_source_instance_summary(
        &self,
        instance: &EirInstance,
        summaries: &mut BTreeMap<DriverSummaryOriginKey, DriverCellSummary>,
    ) {
        let Some(summary) = self.opaque_summaries.get(instance.module()) else {
            return;
        };
        if summary.kind() != OpaqueItemKind::SourceCell {
            return;
        }
        let key = DriverSummaryOriginKey::from_origin(instance.origin());
        summaries.entry(key).or_insert_with(|| {
            DriverCellSummary::new(
                summary.callable(),
                instance.source_name(),
                instance.origin().clone(),
            )
        });
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DriverSummaryOriginKey {
    source: SourceId,
    start: usize,
    end: usize,
    expansion_stack: Vec<DriverSummaryExpansionKey>,
}

impl DriverSummaryOriginKey {
    fn from_origin(origin: &crate::eir::EirOrigin) -> Self {
        let span = origin.span();
        Self {
            source: span.source,
            start: span.start,
            end: span.end,
            expansion_stack: origin
                .expansion_stack()
                .iter()
                .map(DriverSummaryExpansionKey::from_expansion)
                .collect(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DriverSummaryExpansionKey {
    callable: String,
    instance: String,
    source: SourceId,
    start: usize,
    end: usize,
}

impl DriverSummaryExpansionKey {
    fn from_expansion(expansion: &crate::eir::EirExpansion) -> Self {
        let span = expansion.span();
        Self {
            callable: expansion.callable().to_string(),
            instance: expansion.instance().to_string(),
            source: span.source,
            start: span.start,
            end: span.end,
        }
    }
}

#[cfg(test)]
mod tests;
