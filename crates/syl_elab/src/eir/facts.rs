use super::{EirBound, EirExpr, EirGuard, EirGuardFrame, EirOrigin, EirPlace};
use super::{
    EirConnection, EirDesignFacts, EirDirection, EirDrive, EirDriveInput, EirDriveKind,
    EirInstance, EirItem, EirModule, EirObject, EirObjectKind, EirPort, EirRead, EirSignalActivity,
};
use crate::{CompileError, DriverError, EirError};
use std::collections::BTreeMap;
use syl_sema::OpaqueSummaryTable;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RootKind {
    Packed,
    Memory,
}

type Roots<'a> = BTreeMap<&'a str, RootKind>;

/// Signatures are visible throughout the design. Projection indices can
/// additionally refer to hardware objects already declared in their module.
struct ModuleIndex<'design> {
    has_inout: bool,
    ports: BTreeMap<&'design str, &'design [EirPort]>,
    roots: BTreeMap<&'design str, Roots<'design>>,
}

impl<'design> ModuleIndex<'design> {
    fn roots_for(&mut self, module: &'design str) -> &mut Roots<'design> {
        self.roots.entry(module).or_insert_with(|| {
            self.ports[module]
                .iter()
                .map(|p| (p.name(), RootKind::Packed))
                .collect()
        })
    }
}

#[non_exhaustive]
pub(crate) struct EirFactCollector<'design, 'scope> {
    objects: &'scope mut Vec<EirObject>,
    drives: &'scope mut Vec<EirDrive>,
    reads: &'scope mut Vec<EirRead>,
    opaque_summaries: &'scope OpaqueSummaryTable,
    index: &'scope mut ModuleIndex<'design>,
    module: &'design str,
    guard_stack: Vec<EirGuardFrame>,
    guarded_roots: Vec<(&'design str, Option<RootKind>)>,
}

impl<'design> EirFactCollector<'design, '_> {
    pub(crate) fn collect(
        modules: &'design [EirModule],
        opaque_summaries: &OpaqueSummaryTable,
    ) -> Result<EirDesignFacts, CompileError> {
        let mut index = ModuleIndex {
            has_inout: modules
                .iter()
                .flat_map(|m| m.ports())
                .any(|p| p.direction() == EirDirection::InOut),
            ports: modules
                .iter()
                .map(|module| (module.name(), module.ports()))
                .collect(),
            roots: BTreeMap::new(),
        };
        let mut objects = Vec::new();
        let mut drives = Vec::new();
        let mut reads = Vec::new();
        for module in modules {
            EirFactCollector {
                objects: &mut objects,
                drives: &mut drives,
                reads: &mut reads,
                opaque_summaries,
                index: &mut index,
                module: module.name(),
                guard_stack: Vec::new(),
                guarded_roots: Vec::new(),
            }
            .collect_items(module.items())?;
        }
        Ok(EirDesignFacts::new(objects, drives, reads))
    }

    fn collect_items(&mut self, items: &'design [EirItem]) -> Result<(), CompileError> {
        for item in items {
            match item {
                EirItem::MemoryDecl {
                    name,
                    elem_width,
                    origin,
                    ..
                } => {
                    self.declare_root(name, RootKind::Memory);
                    self.objects.push(EirObject::new(super::EirObjectInput {
                        module: self.module.to_owned(),
                        name: name.clone(),
                        width: elem_width.clone(),
                        guard: self.guard(),
                        kind: EirObjectKind::Memory,
                        activity: EirSignalActivity::Required,
                        origin: origin.clone(),
                    }));
                }
                EirItem::MemoryWrite { reads, origin, .. } => self.record_reads(reads, origin)?,
                EirItem::StaticParam { .. } => {}
                EirItem::Signal {
                    activity,
                    width,
                    name,
                    origin,
                    ..
                } => {
                    self.declare_root(name, RootKind::Packed);
                    self.objects.push(EirObject::new(super::EirObjectInput {
                        module: self.module.to_owned(),
                        name: name.clone(),
                        width: width.clone(),
                        guard: self.guard(),
                        kind: EirObjectKind::Signal,
                        activity: *activity,
                        origin: origin.clone(),
                    }));
                }
                EirItem::Storage {
                    width,
                    name,
                    origin,
                    ..
                } => {
                    self.declare_root(name, RootKind::Packed);
                    self.objects.push(EirObject::new(super::EirObjectInput {
                        module: self.module.to_owned(),
                        name: name.clone(),
                        width: width.clone(),
                        guard: self.guard(),
                        kind: EirObjectKind::Storage,
                        activity: EirSignalActivity::Required,
                        origin: origin.clone(),
                    }));
                }
                EirItem::Drive {
                    lhs,
                    rhs,
                    reads,
                    origin,
                    ..
                } => {
                    self.drives.push(EirDrive::new(EirDriveInput {
                        output_port: None,
                        module: self.module.to_owned(),
                        target: lhs.clone(),
                        kind: EirDriveKind::Continuous,
                        value: Some(rhs.clone()),
                        guard: self.guard(),
                        origin: origin.clone(),
                    }));
                    self.record_reads(reads, origin)?;
                }
                EirItem::ClockedStorage {
                    target,
                    reads,
                    origin,
                    ..
                }
                | EirItem::MemorySyncRead {
                    target,
                    reads,
                    origin,
                    ..
                } => {
                    self.drives.push(EirDrive::new(EirDriveInput {
                        output_port: None,
                        module: self.module.to_owned(),
                        target: target.clone(),
                        kind: EirDriveKind::Next,
                        value: None,
                        guard: self.guard(),
                        origin: origin.clone(),
                    }));
                    self.record_reads(reads, origin)?;
                }
                EirItem::CellExpansion(expansion) => {
                    let _cell_identity = (expansion.callable(), expansion.instance());
                    self.collect_items(expansion.items())?;
                }
                EirItem::SymbolicStaticIf {
                    label,
                    origin,
                    then_items,
                    else_items,
                    ..
                } => {
                    let span = origin.span();
                    self.with_guard(EirGuardFrame::if_then(label, span), then_items)?;
                    self.with_guard(EirGuardFrame::if_else(label, span), else_items)?;
                }
                EirItem::SymbolicStaticFor {
                    index,
                    start,
                    end,
                    label,
                    origin,
                    items,
                    ..
                } => self.with_guard(
                    EirGuardFrame::loop_frame(
                        label,
                        index,
                        EirBound::from_expr(start.clone()),
                        EirBound::from_expr(end.clone()),
                        origin.span(),
                    ),
                    items,
                )?,
                EirItem::Instance(instance) => self.record_instance_facts(instance)?,
                EirItem::ClockedAssert { reads, origin, .. }
                | EirItem::ClockedLog { reads, origin, .. } => {
                    self.record_reads(reads, origin)?;
                }
                EirItem::InitialError { .. } => {}
            }
        }
        Ok(())
    }

    fn declare_root(&mut self, name: &'design str, kind: RootKind) {
        let prior = self.index.roots_for(self.module).insert(name, kind);
        if !self.guard_stack.is_empty() {
            self.guarded_roots.push((name, prior));
        }
    }

    fn with_guard(
        &mut self,
        guard: EirGuardFrame,
        items: &'design [EirItem],
    ) -> Result<(), CompileError> {
        let mark = self.guarded_roots.len();
        // A symbolic loop index is an elaboration value, even if a parent
        // signal happens to share its physical spelling.
        let shadowed = match &guard {
            EirGuardFrame::Loop { index, .. } => self
                .index
                .roots_for(self.module)
                .remove_entry(index.as_str()),
            _ => None,
        };
        self.guard_stack.push(guard);
        let result = self.collect_items(items);
        self.guard_stack.pop();
        if mark < self.guarded_roots.len() || shadowed.is_some() {
            let roots = self.index.roots_for(self.module);
            // Restore both visibility and kind when leaving nested scopes.
            for (name, prior) in self.guarded_roots.drain(mark..).rev() {
                if let Some(kind) = prior {
                    roots.insert(name, kind);
                } else {
                    roots.remove(name);
                }
            }
            roots.extend(shadowed);
        }
        result
    }

    fn record_reads(&mut self, reads: &[EirExpr], origin: &EirOrigin) -> Result<(), CompileError> {
        let guard = self.guard();
        for read in reads {
            let place = EirPlace::try_from(read).map_err(|_| {
                CompileError::lowering_at(
                    EirError::UnsupportedHardwareValueExpression,
                    origin.span(),
                )
            })?;
            self.reads.push(EirRead::new(
                self.module,
                place,
                guard.clone(),
                origin.clone(),
            ));
        }
        Ok(())
    }

    fn record_instance_facts(&mut self, instance: &EirInstance) -> Result<(), CompileError> {
        // A physical inout joins two nets for the life of the instance. A
        // run-time index needs a bidirectional switch, unlike an output
        // driver whose enable can simply be decoded for each lane.
        if let Some(&ports) = self.index.ports.get(instance.module()) {
            for port in ports
                .iter()
                .filter(|p| p.direction() == EirDirection::InOut)
            {
                let Some(connection) = instance
                    .connections()
                    .iter()
                    .find(|c| c.formal() == port.name())
                else {
                    continue;
                };
                let mut indices = EirReadPlaceCollector::new(self.index.roots_for(self.module));
                indices.collect_projection_indices(connection.actual());
                if !indices.places.is_empty() {
                    return Err(CompileError::driver_error(
                        DriverError::DynamicInoutConnection {
                            port: format!("{}.{}", instance.module(), port.name()),
                        },
                        instance.origin().span(),
                    ));
                }
            }
        }
        if let Some(summary) = self.opaque_summaries.get(instance.module()) {
            return self.record_summary_instance_facts(instance, summary);
        }
        self.record_signature_instance_facts(instance)
    }

    fn record_signature_instance_facts(
        &mut self,
        instance: &EirInstance,
    ) -> Result<(), CompileError> {
        let guard = self.guard();
        let ports = self
            .index
            .ports
            .get(instance.module())
            .copied()
            .ok_or_else(|| {
                CompileError::lowering_at(
                    DriverError::UnknownHardwareObject {
                        module: self.module.to_owned(),
                        name: instance.module().to_string(),
                    },
                    instance.origin().span(),
                )
            })?;
        let origin = instance.origin();
        for connection in instance.connections() {
            let Some(port) = ports.iter().find(|port| port.name() == connection.formal()) else {
                return Err(CompileError::lowering_at(
                    DriverError::UnknownParameter {
                        name: connection.formal().to_string(),
                        callable: instance.module().to_string(),
                    },
                    origin.span(),
                ));
            };
            let actual = connection.actual();
            match port.direction() {
                EirDirection::In => self.record_instance_reads(actual, &guard, origin),
                EirDirection::Out => {
                    self.record_instance_drive(instance, connection, &guard, None)?
                }
                EirDirection::InOut => {
                    self.record_instance_reads(actual, &guard, origin);
                    let unknown = EirExpr::unsupported("instance inout enable is unknown");
                    self.record_instance_drive(instance, connection, &guard, Some(unknown))?;
                }
            }
        }
        Ok(())
    }

    fn record_summary_instance_facts(
        &mut self,
        instance: &EirInstance,
        summary: &syl_sema::OpaqueItemSummary,
    ) -> Result<(), CompileError> {
        let guard = self.guard();
        for path in summary.driven_fields() {
            let formal = path.flattened();
            if instance.open_outputs().contains(&formal) {
                continue;
            }
            let connection = Self::instance_connection(instance, &formal)?;
            self.record_instance_drive(instance, connection, &guard, None)?;
        }
        for path in summary.consumed_fields() {
            let connection = Self::instance_connection(instance, &path.flattened())?;
            self.record_instance_reads(connection.actual(), &guard, instance.origin());
        }
        Ok(())
    }

    fn record_instance_reads(&mut self, actual: &EirExpr, guard: &EirGuard, origin: &EirOrigin) {
        let roots = self.index.roots_for(self.module);
        for place in EirReadPlaceCollector::new(roots).collect(actual) {
            self.reads.push(EirRead::new(
                self.module,
                place,
                guard.clone(),
                origin.clone(),
            ));
        }
    }

    fn record_instance_drive(
        &mut self,
        instance: &EirInstance,
        connection: &EirConnection,
        guard: &EirGuard,
        value: Option<EirExpr>,
    ) -> Result<(), CompileError> {
        let origin = instance.origin();
        let target = EirPlace::try_from(connection.actual()).map_err(|_| {
            CompileError::lowering_at(EirError::UnsupportedHardwareValueExpression, origin.span())
        })?;
        self.drives.push(EirDrive::new(EirDriveInput {
            output_port: (self.index.has_inout && value.is_none())
                .then(|| instance.output(connection)),
            module: self.module.to_owned(),
            target,
            kind: EirDriveKind::Continuous,
            value,
            guard: guard.clone(),
            origin: origin.clone(),
        }));
        Ok(())
    }

    fn instance_connection<'a>(
        instance: &'a EirInstance,
        formal: &str,
    ) -> Result<&'a EirConnection, CompileError> {
        instance
            .connections()
            .iter()
            .find(|connection| connection.formal() == formal)
            .ok_or_else(|| {
                CompileError::lowering_at(
                    DriverError::UnknownParameter {
                        name: formal.to_string(),
                        callable: instance.module().to_string(),
                    },
                    instance.origin().span(),
                )
            })
    }

    fn guard(&self) -> EirGuard {
        if self.guard_stack.is_empty() {
            EirGuard::root()
        } else {
            EirGuard::from_frames(&self.guard_stack)
        }
    }
}

#[non_exhaustive]
struct EirReadPlaceCollector<'a> {
    places: Vec<EirPlace>,
    hardware_roots: &'a Roots<'a>,
}

impl<'a> EirReadPlaceCollector<'a> {
    fn new(hardware_roots: &'a Roots<'a>) -> Self {
        Self {
            places: Vec::new(),
            hardware_roots,
        }
    }

    fn collect(mut self, expr: &EirExpr) -> Vec<EirPlace> {
        self.collect_expr(expr);
        self.places.sort_by_key(|place| place.to_expr().fact_key());
        self.places.dedup_by_key(|place| place.to_expr().fact_key());
        self.places
    }

    fn collect_expr(&mut self, expr: &EirExpr) {
        self.collect_expr_with_root_filter(expr, RootFilter::AllowUnknown);
    }

    fn collect_known_root_expr(&mut self, expr: &EirExpr) {
        self.collect_expr_with_root_filter(expr, RootFilter::KnownOnly);
    }

    fn collect_expr_with_root_filter(&mut self, expr: &EirExpr, root_filter: RootFilter) {
        if let Ok(mut place) = EirPlace::try_from(expr) {
            let root = self.hardware_roots.get(place.root_name());
            if matches!(root_filter, RootFilter::AllowUnknown) || root.is_some() {
                if root == Some(&RootKind::Memory) {
                    place.remove_memory_address();
                }
                self.places.push(place);
                self.collect_projection_indices(expr);
            }
            return;
        }
        if expr.visit_selected_reads(|part| self.collect_expr_with_root_filter(part, root_filter)) {
            return;
        }
        match expr {
            EirExpr::Unary { expr, .. } => self.collect_expr_with_root_filter(expr, root_filter),
            EirExpr::Binary { left, right, .. } => {
                self.collect_expr_with_root_filter(left, root_filter);
                self.collect_expr_with_root_filter(right, root_filter);
            }
            EirExpr::Mux {
                cond,
                then_value,
                else_value,
            } => {
                self.collect_expr_with_root_filter(cond, root_filter);
                self.collect_expr_with_root_filter(then_value, root_filter);
                self.collect_expr_with_root_filter(else_value, root_filter);
            }
            EirExpr::Select { arms, default, .. } => {
                for arm in arms {
                    self.collect_expr_with_root_filter(arm.guard(), root_filter);
                    self.collect_expr_with_root_filter(arm.value(), root_filter);
                }
                self.collect_expr_with_root_filter(default, root_filter);
            }
            EirExpr::Concat(parts) => {
                for part in parts {
                    self.collect_expr_with_root_filter(part, root_filter);
                }
            }
            EirExpr::Slice { value, .. } => self.collect_expr_with_root_filter(value, root_filter),
            EirExpr::IndexedPartSelect { value, index, .. } | EirExpr::Index { value, index } => {
                self.collect_expr_with_root_filter(value, root_filter);
                self.collect_expr_with_root_filter(index, root_filter);
            }
            EirExpr::Call { name, args } => {
                for arg in EirExpr::call_data_args(name, args) {
                    self.collect_expr_with_root_filter(arg, root_filter);
                }
            }
            EirExpr::Ident(_)
            | EirExpr::Int(_)
            | EirExpr::Bool(_)
            | EirExpr::Str(_)
            | EirExpr::HighZ
            | EirExpr::Zero
            | EirExpr::Unsupported { .. } => {}
        }
    }

    fn collect_projection_indices(&mut self, expr: &EirExpr) {
        match expr {
            EirExpr::Slice { value, .. } => self.collect_projection_indices(value),
            EirExpr::IndexedPartSelect { value, index, .. } | EirExpr::Index { value, index } => {
                self.collect_projection_indices(value);
                self.collect_known_root_expr(index);
            }
            EirExpr::Ident(_)
            | EirExpr::Int(_)
            | EirExpr::Bool(_)
            | EirExpr::Str(_)
            | EirExpr::HighZ
            | EirExpr::Zero
            | EirExpr::Unary { .. }
            | EirExpr::Binary { .. }
            | EirExpr::Mux { .. }
            | EirExpr::Select { .. }
            | EirExpr::Concat(_)
            | EirExpr::Call { .. }
            | EirExpr::Unsupported { .. } => {}
        }
    }
}

#[derive(Clone, Copy)]
#[non_exhaustive]
enum RootFilter {
    AllowUnknown,
    KnownOnly,
}

#[cfg(test)]
mod tests;
