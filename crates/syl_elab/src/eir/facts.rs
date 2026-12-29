use super::{EirBound, EirExpr, EirGuard, EirGuardFrame, EirOrigin, EirPlace};
use super::{
    EirDesignFacts, EirDirection, EirDrive, EirDriveInput, EirDriveKind, EirInstance, EirItem,
    EirModule, EirObject, EirObjectKind, EirPort, EirRead, EirSignalActivity,
};
use crate::{CompileError, DriverError, EirError};
use std::collections::{BTreeMap, BTreeSet};
use syl_sema::OpaqueSummaryTable;

/// Signatures are visible throughout the design. Projection indices can
/// additionally refer to hardware objects already declared in their module.
struct ModuleIndex<'design> {
    ports: BTreeMap<&'design str, &'design [EirPort]>,
    roots: BTreeMap<&'design str, BTreeSet<&'design str>>,
}

impl<'design> ModuleIndex<'design> {
    fn roots_for(&mut self, module: &'design str) -> &mut BTreeSet<&'design str> {
        self.roots
            .entry(module)
            .or_insert_with(|| self.ports[module].iter().map(EirPort::name).collect())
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
    guarded_roots: Vec<&'design str>,
}

impl<'design> EirFactCollector<'design, '_> {
    pub(crate) fn collect(
        modules: &'design [EirModule],
        opaque_summaries: &OpaqueSummaryTable,
    ) -> Result<EirDesignFacts, CompileError> {
        let mut index = ModuleIndex {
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
                    self.declare_root(name);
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
                    self.declare_root(name);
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
                    self.declare_root(name);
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

    fn declare_root(&mut self, name: &'design str) {
        // Only roll back names introduced by this guard. A shadowed parent
        // root must still be visible when the guard ends.
        if self.index.roots_for(self.module).insert(name) && !self.guard_stack.is_empty() {
            self.guarded_roots.push(name);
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
            EirGuardFrame::Loop { index, .. } => {
                self.index.roots_for(self.module).take(index.as_str())
            }
            _ => None,
        };
        self.guard_stack.push(guard);
        let result = self.collect_items(items);
        self.guard_stack.pop();
        if mark < self.guarded_roots.len() || shadowed.is_some() {
            let roots = self.index.roots_for(self.module);
            for name in self.guarded_roots.drain(mark..) {
                roots.remove(name);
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
                EirDirection::Out => self.record_instance_drive(actual, &guard, origin, None)?,
                EirDirection::InOut => {
                    self.record_instance_reads(actual, &guard, origin);
                    let unknown = EirExpr::unsupported("instance inout enable is unknown");
                    self.record_instance_drive(actual, &guard, origin, Some(unknown))?;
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
            let actual = Self::instance_connection(instance, &path.flattened())?;
            self.record_instance_drive(actual, &guard, instance.origin(), None)?;
        }
        for path in summary.consumed_fields() {
            let actual = Self::instance_connection(instance, &path.flattened())?;
            self.record_instance_reads(actual, &guard, instance.origin());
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
        actual: &EirExpr,
        guard: &EirGuard,
        origin: &EirOrigin,
        value: Option<EirExpr>,
    ) -> Result<(), CompileError> {
        let target = EirPlace::try_from(actual).map_err(|_| {
            CompileError::lowering_at(EirError::UnsupportedHardwareValueExpression, origin.span())
        })?;
        self.drives.push(EirDrive::new(EirDriveInput {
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
    ) -> Result<&'a EirExpr, CompileError> {
        instance
            .connections()
            .iter()
            .find(|connection| connection.formal() == formal)
            .map(|connection| connection.actual())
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
    hardware_roots: &'a BTreeSet<&'a str>,
}

impl<'a> EirReadPlaceCollector<'a> {
    fn new(hardware_roots: &'a BTreeSet<&'a str>) -> Self {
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
        if let Ok(place) = EirPlace::try_from(expr) {
            if root_filter.allows(&place, self.hardware_roots) {
                self.places.push(place);
                self.collect_projection_indices(expr);
            }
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
            EirExpr::Call { args, .. } => {
                for arg in args {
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

impl RootFilter {
    fn allows(&self, place: &EirPlace, hardware_roots: &BTreeSet<&str>) -> bool {
        match self {
            Self::AllowUnknown => true,
            Self::KnownOnly => EirPlaceRoot::new(place)
                .name()
                .is_some_and(|root| hardware_roots.contains(root)),
        }
    }
}

#[non_exhaustive]
struct EirPlaceRoot<'a> {
    place: &'a EirPlace,
}

impl<'a> EirPlaceRoot<'a> {
    fn new(place: &'a EirPlace) -> Self {
        Self { place }
    }

    fn name(&self) -> Option<&'a str> {
        let mut place = self.place;
        loop {
            match place {
                EirPlace::Ident(name) => return Some(name),
                EirPlace::Slice { base, .. }
                | EirPlace::IndexedPartSelect { base, .. }
                | EirPlace::Index { base, .. } => place = base,
            }
        }
    }
}

#[cfg(test)]
mod tests;
