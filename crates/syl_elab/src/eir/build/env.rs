use crate::{
    const_eval::ConstValue,
    eir::{EirExpansion, EirExpr, EirItem, EirOrigin},
    mir::MirTypeRef,
    program::{ElabBlock, ElabStmt},
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};
use syl_hir::DefId;
use syl_span::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum NumberingValue {
    Counter(u64),
}

impl NumberingValue {
    pub(crate) fn value(self) -> u64 {
        match self {
            Self::Counter(value) => value,
        }
    }
}

#[derive(Clone)]
#[non_exhaustive]
pub(crate) struct VarInfo {
    pub(crate) is_memory: bool,
    pub(crate) code: EirExpr,
    pub(crate) ty: MirTypeRef,
    pub(super) constant_word: Option<ConstValue>,
    pub(crate) software_local: bool,
    pub(crate) numbering_value: Option<NumberingValue>,
}

#[derive(Default)]
struct LabelSeries {
    assigned: HashMap<Span, usize>,
    next: usize,
}

#[derive(Clone, Copy)]
pub(super) enum CapturedRoot {
    Static,
    Memory,
}

#[derive(Default, Clone)]
#[non_exhaustive]
pub(crate) struct Env {
    // Saturating subtraction applies to constant nat expressions only.
    pub(super) natural_arithmetic: bool,
    // Physical symbols in substituted arguments outlive the caller's lexical
    // bindings. Keep their read semantics without exposing names to the callee.
    pub(super) captured_roots: Rc<HashMap<String, CapturedRoot>>,
    pub(crate) vars: HashMap<String, VarInfo>,
    pub(super) software_declarations: HashMap<String, Span>,
    pub(crate) type_replacements: HashMap<String, MirTypeRef>,
    // Pairs of signal declarations and drives for computed update bases.
    // Map expansions share their caller's statement, branches get a new list.
    pub(super) update_bases: Rc<RefCell<Vec<(EirItem, EirItem)>>>,
    // Clones for generated branches share the enclosing module's numbering.
    labels: Rc<RefCell<HashMap<String, LabelSeries>>>,
    reserved: Rc<HashSet<String>>,
    enclosing: Vec<Rc<HashSet<String>>>,
    nested_names: Rc<HashSet<String>>,
    scoped_names: HashMap<String, Option<String>>,
    // Physical view roots and fields can flatten to the same spelling as a
    // scalar declaration. Keep only the leaves that needed a different wire.
    view_wires: HashMap<String, String>,
    control_aliases: HashMap<String, String>,
    vars_by_static_type: HashMap<String, Vec<String>>,
    /// An enclosing generate condition or loop bound is still symbolic.
    pub(super) deferred_guards: bool,
    pub(crate) expansion_stack: Vec<EirExpansion>,
    pub(crate) owner: Option<DefId>,
    pub(crate) prefix: Option<String>,
    pub(crate) expr_place_prefix: Option<String>,
    /// A static loop has been unrolled into this RTL scope. Source bindings
    /// need its generated prefix too, since no generate block remains.
    pub(super) unrolled: bool,
}

impl Env {
    pub(super) fn declare_static_name(&mut self, name: &str) {
        Rc::make_mut(&mut self.captured_roots).insert(name.to_owned(), CapturedRoot::Static);
    }

    pub(super) fn declare_memory_name(&mut self, name: &str) {
        Rc::make_mut(&mut self.captured_roots).insert(name.to_owned(), CapturedRoot::Memory);
    }

    pub(super) fn map_scope(&self, owner: DefId) -> Self {
        Self {
            update_bases: Rc::clone(&self.update_bases),
            captured_roots: Rc::clone(&self.captured_roots),
            labels: Rc::clone(&self.labels),
            enclosing: self.enclosing.clone(),
            reserved: Rc::clone(&self.reserved),
            nested_names: Rc::clone(&self.nested_names),
            expansion_stack: self.expansion_stack.clone(),
            ..Self::with_owner(owner)
        }
    }

    pub(super) fn update_label(&self) -> String {
        self.allocate_label("syl_update", None, &self.nested_names)
    }

    pub(crate) fn with_owner(owner: DefId) -> Self {
        Self {
            owner: Some(owner),
            ..Self::default()
        }
    }

    /// In-place expansion creates an independent Syl scope but shares the
    /// caller's RTL namespace. Borrow the already reserved names at each
    /// level without copying every caller declaration per expansion.
    pub(super) fn inline_scope(&self, prefix: impl Into<String>) -> Self {
        let mut enclosing = self.enclosing.clone();
        enclosing.push(Rc::clone(&self.reserved));
        Self {
            enclosing,
            captured_roots: Rc::clone(&self.captured_roots),
            deferred_guards: self.deferred_guards,
            expansion_stack: self.expansion_stack.clone(),
            prefix: Some(prefix.into()),
            ..Self::default()
        }
    }

    fn is_reserved(&self, reserved: &HashSet<String>, name: &str) -> bool {
        reserved.contains(name) || self.enclosing.iter().any(|scope| scope.contains(name))
    }

    pub(crate) fn insert(&mut self, name: impl Into<String>, code: EirExpr, ty: MirTypeRef) {
        let numbering_value = Self::default_numbering_value(&code);
        self.insert_with_numbering(name, code, ty, numbering_value);
    }

    pub(super) fn insert_hardware_constant(
        &mut self,
        name: &str,
        code: EirExpr,
        ty: MirTypeRef,
        constant_word: Option<ConstValue>,
    ) {
        self.insert_var(
            name,
            VarInfo {
                is_memory: false,
                code,
                ty,
                constant_word,
                software_local: false,
                numbering_value: None,
            },
        );
    }

    pub(crate) fn insert_with_numbering(
        &mut self,
        name: impl Into<String>,
        code: EirExpr,
        ty: MirTypeRef,
        numbering_value: Option<NumberingValue>,
    ) {
        self.insert_var(
            name,
            VarInfo {
                is_memory: false,
                code,
                ty,
                constant_word: None,
                software_local: false,
                numbering_value,
            },
        );
    }

    pub(crate) fn insert_software_local(
        &mut self,
        name: impl Into<String>,
        code: EirExpr,
        ty: MirTypeRef,
    ) {
        let numbering_value = Self::default_numbering_value(&code);
        self.insert_var(
            name,
            VarInfo {
                is_memory: false,
                code,
                ty,
                constant_word: None,
                software_local: true,
                numbering_value,
            },
        );
    }

    pub(crate) fn insert_software_local_with_numbering(
        &mut self,
        name: impl Into<String>,
        code: EirExpr,
        ty: MirTypeRef,
        numbering_value: Option<NumberingValue>,
    ) {
        self.insert_var(
            name,
            VarInfo {
                is_memory: false,
                code,
                ty,
                constant_word: None,
                software_local: true,
                numbering_value,
            },
        );
    }

    fn insert_var(&mut self, name: impl Into<String>, var: VarInfo) {
        let name = name.into();
        if var.software_local {
            // The previous value may have been captured by an earlier call.
            self.type_replacements.remove(&name);
        }
        let static_type = var.ty.type_name().map(ToOwned::to_owned);
        if let Some(previous) = self.vars.insert(name.clone(), var)
            && let Some(static_type) = previous.ty.type_name().map(ToOwned::to_owned)
            && let Some(names) = self.vars_by_static_type.get_mut(&static_type)
        {
            names.retain(|existing| existing != &name);
            if names.is_empty() {
                self.vars_by_static_type.remove(&static_type);
            }
        }
        if let Some(static_type) = static_type {
            self.vars_by_static_type
                .entry(static_type)
                .or_default()
                .push(name);
        }
    }

    fn default_numbering_value(code: &EirExpr) -> Option<NumberingValue> {
        match code {
            EirExpr::Int(value) => Some(NumberingValue::Counter(*value)),
            _ => None,
        }
    }

    pub(crate) fn var(&self, name: &str) -> Option<&VarInfo> {
        self.vars.get(name)
    }

    // An inner declaration may shadow a mutable local or one of its fields.
    pub(super) fn outer_software_var(&self, name: &str, outer: &Env) -> Option<&VarInfo> {
        let root = name.split_once('.').map_or(name, |(root, _)| root);
        if self.software_declarations.get(root) != outer.software_declarations.get(root) {
            return None;
        }
        self.var(name).filter(|var| var.software_local)
    }

    pub(super) fn allocate_view_wire(&mut self, root: &str, field: &str, span: Span) -> String {
        let preferred = format!("{root}_{field}");
        let mut wire = self.generated_binding(preferred.clone(), span);
        // A numbered fallback can itself be an earlier flattened field.
        while self.is_reserved(&self.reserved, &wire) {
            wire = self.wire_label(&wire, span);
        }
        if wire != preferred {
            self.view_wires
                .insert(format!("{root}.{field}"), wire.clone());
        }
        self.reserve_physical_name(&wire);
        wire
    }

    pub(super) fn view_wire(&self, root: &str, field: &str) -> String {
        if !self.view_wires.is_empty()
            && let Some(wire) = self.view_wires.get(&format!("{root}.{field}"))
        {
            return wire.clone();
        }
        format!("{root}_{field}")
    }

    // Return wires and captured scalar arguments share the caller's RTL
    // namespace. A child declaration with the same spelling needs a fresh name.
    pub(super) fn reserve_physical_name(&mut self, physical: &str) {
        Rc::make_mut(&mut self.reserved).insert(physical.to_owned());
        self.scoped_names.entry(physical.to_owned()).or_default();
    }

    pub(crate) fn local_name(&self, name: &str) -> String {
        let key = self.qualified_name(name);
        match self.scoped_names.get(&key) {
            Some(Some(physical)) => physical.clone(),
            _ => key,
        }
    }

    fn qualified_name(&self, name: &str) -> String {
        self.prefix
            .as_ref()
            .map(|prefix| format!("{prefix}_{name}"))
            .unwrap_or_else(|| name.to_string())
    }

    pub(crate) fn origin(&self, span: Span) -> EirOrigin {
        EirOrigin::new(span, self.expansion_stack.clone())
    }

    /// A wire crossing generate boundaries must avoid declarations in either
    /// branch, including nested blocks. Local loop indices and instance names
    /// only reserve names visible in their own scope.
    pub(super) fn reserve_declarations(&mut self, body: &ElabBlock) {
        let mut names = (*self.reserved).clone();
        names.extend(self.vars.keys().cloned());
        let mut blocks = vec![body];
        while let Some(block) = blocks.pop() {
            for stmt in &block.stmts {
                match stmt {
                    ElabStmt::Let { name, .. }
                    | ElabStmt::Signal { name, .. }
                    | ElabStmt::Mem { name, .. }
                    | ElabStmt::Reg { name, .. }
                    | ElabStmt::Const { name, .. } => {
                        names.insert(self.qualified_name(name));
                    }
                    ElabStmt::ElabIf {
                        then_block,
                        else_block,
                        ..
                    } => {
                        blocks.push(then_block);
                        if let Some(block) = else_block {
                            blocks.push(block);
                        }
                    }
                    ElabStmt::ElabFor { body, .. } => blocks.push(body),
                    _ => {}
                }
            }
        }
        self.nested_names = Rc::new(names);
    }

    /// Captured expressions contain physical names. Preserve references to
    /// enclosing declarations even when a child block reuses a Syl name.
    /// Keys include the expansion prefix, so unrolled iterations stay distinct.
    pub(super) fn enter_scope(&mut self, body: &ElabBlock) {
        Rc::make_mut(&mut self.reserved).extend(self.vars.keys().cloned());
        let mut declarations = Vec::new();
        for stmt in &body.stmts {
            let (name, span) = match stmt {
                ElabStmt::Let { name, span, .. }
                | ElabStmt::Signal { name, span, .. }
                | ElabStmt::Mem { name, span, .. }
                | ElabStmt::Reg { name, span, .. }
                | ElabStmt::Const { name, span, .. } => (name, *span),
                _ => continue,
            };
            let key = self.qualified_name(name);
            // A local can also collide with a flattened port or a scalar
            // captured from an enclosing inline expansion.
            let shadowed =
                self.scoped_names.contains_key(&key) || self.is_reserved(&self.reserved, &key);
            let renamed = shadowed.then(|| self.wire_label(&format!("syl_shadow_{key}"), span));
            let reserved = Rc::make_mut(&mut self.reserved);
            reserved.insert(key.clone());
            reserved.extend(renamed.iter().cloned());
            declarations.push((key, renamed));
        }
        self.scoped_names.extend(declarations);
        for name in self.vars.keys() {
            let key = self.qualified_name(name);
            self.scoped_names.entry(key).or_default();
        }
    }

    /// An inline local such as `a.b_payload` can precede a caller's `a_b.payload`.
    /// Keep the emitted names, excluding formals bound to existing expressions.
    pub(super) fn reserve_inline_wires(&mut self, child: Self) {
        // Release the child's shared reservation set before extending our own.
        drop(child.enclosing);
        for (key, renamed) in child.scoped_names {
            let physical = renamed.unwrap_or(key);
            if child.reserved.contains(&physical) {
                self.reserve_physical_name(&physical);
            }
        }
    }

    /// A statically selected branch emits its items in the enclosing RTL
    /// scope. Reserve their names for siblings without exposing the bindings.
    pub(super) fn reserve_flattened(&mut self, child: &Self) {
        let reserved = Rc::make_mut(&mut self.reserved);
        for name in child.scoped_names.keys() {
            if !self.scoped_names.contains_key(name) {
                reserved.insert(name.clone());
                self.scoped_names.insert(name.clone(), None);
            }
        }
    }

    pub(super) fn generated_binding(&self, name: String, span: Span) -> String {
        if self.is_reserved(&self.reserved, &name) || self.nested_names.contains(&name) {
            self.wire_label(&name, span)
        } else {
            name
        }
    }

    pub(super) fn wire_label(&self, prefix: &str, span: Span) -> String {
        self.allocate_label(prefix, Some(span), &self.nested_names)
    }

    pub(crate) fn unique_label(&self, prefix: &str, span: Span) -> String {
        self.allocate_label(prefix, Some(span), &self.reserved)
    }

    /// Allocate once per emitted loop or conditional. Unrolling can emit
    /// several sibling constructs with the same source span.
    pub(super) fn generate_label(&self, prefix: &str) -> String {
        self.allocate_label(prefix, None, &self.reserved)
    }

    /// An unrolled loop emits its children as siblings, not inside a
    /// generate block. Keep the whole prefix clear of source declarations.
    pub(super) fn unrolled_label(&self, prefix: &str) -> String {
        loop {
            let label = self.generate_label(prefix);
            let stem = format!("{label}_");
            if !self
                .nested_names
                .iter()
                .chain(self.enclosing.iter().flat_map(|scope| scope.iter()))
                .any(|name| name.starts_with(&stem))
            {
                return label;
            }
        }
    }

    fn allocate_label(
        &self,
        prefix: &str,
        span: Option<Span>,
        reserved: &HashSet<String>,
    ) -> String {
        let mut label = prefix.to_string();
        for expansion in &self.expansion_stack {
            label.push('_');
            for ch in expansion.instance().chars() {
                if ch.is_ascii_alphanumeric() || ch == '_' {
                    label.push(ch);
                } else {
                    label.push('_');
                }
            }
        }
        self.numbered_label(label, span, prefix == "gen_if", reserved)
    }

    pub(super) fn instance_label(&self, name: String, span: Span) -> String {
        if self.is_reserved(&self.reserved, &name) {
            self.numbered_label(name, Some(span), false, &self.reserved)
        } else {
            name
        }
    }

    fn numbered_label(
        &self,
        label: String,
        span: Option<Span>,
        conditional: bool,
        reserved: &HashSet<String>,
    ) -> String {
        let mut labels = self.labels.borrow_mut();
        let series = labels.entry(label.clone()).or_default();
        if let Some(span) = span
            && let Some(suffix) = series.assigned.get(&span)
        {
            return format!("{label}_{suffix}");
        }
        loop {
            let suffix = series.next;
            series.next += 1;
            let candidate = format!("{label}_{suffix}");
            // A conditional occupies two sibling names in generated RTL.
            if !self.is_reserved(reserved, &candidate)
                && (!conditional || !self.is_reserved(reserved, &format!("{candidate}_else")))
            {
                if let Some(span) = span {
                    series.assigned.insert(span, suffix);
                }
                return candidate;
            }
        }
    }

    pub(crate) fn push_expansion(
        &mut self,
        callable: impl Into<String>,
        instance: impl Into<String>,
        span: Span,
        source_name: String,
    ) {
        self.expansion_stack
            .push(EirExpansion::new(callable, instance, span).with_source_name(source_name));
    }

    /// Record only direct wires between controls. A gate or an inverted reset
    /// produces a distinct signal, even when all its inputs have the same domain.
    pub(crate) fn record_control_alias<C: crate::const_eval::ConstValueElaborator + ?Sized>(
        &mut self,
        target: &str,
        source: &str,
        builder: &super::EirBuilder<'_, C>,
    ) {
        let (Some(target), Some(source)) = (self.var(target), self.var(source)) else {
            return;
        };
        let kind = target.ty.type_name();
        if !matches!(kind, Some("Clock" | "Reset")) {
            return;
        }
        let (EirExpr::Ident(lhs), EirExpr::Ident(rhs)) = (&target.code, &source.code) else {
            return;
        };
        let domain = builder.port_domain(&target.ty);
        if lhs != rhs
            && (builder.port_domain(&source.ty) == domain
                || self
                    .vars
                    .values()
                    .any(|v| v.code == source.code && builder.port_domain(&v.ty) == domain))
        {
            self.control_aliases.insert(lhs.clone(), rhs.clone());
        }
    }

    pub(crate) fn control_root(&self, code: &EirExpr) -> EirExpr {
        let EirExpr::Ident(start) = code else {
            return code.clone();
        };
        let mut name = start;
        // A cyclic continuous drive is invalid. Leave it to driver validation.
        for _ in 0..=self.control_aliases.len() {
            let Some(parent) = self.control_aliases.get(name) else {
                return EirExpr::ident(name);
            };
            name = parent;
        }
        code.clone()
    }

    fn unique_control(
        &self,
        kind: &str,
        matches: impl Fn(&VarInfo) -> bool,
    ) -> Result<Option<EirExpr>, (String, String)> {
        let mut candidates = self
            .vars_by_static_type
            .get(kind)
            .into_iter()
            .flatten()
            .filter_map(|name| self.var(name))
            .filter(|v| matches(v))
            .map(|v| self.control_root(&v.code));
        let first = candidates.next();
        if let Some(root) = &first
            && let Some(other) = candidates.find(|v| v != root)
        {
            return Err((root.fact_key(), other.fact_key()));
        }
        Ok(first)
    }

    pub(crate) fn single_by_type(&self, kind: &str) -> Option<EirExpr> {
        self.unique_control(kind, |_| true).ok().flatten()
    }

    pub(crate) fn clock_for_reset<C>(
        &self,
        reset: &VarInfo,
        emitter: &crate::eir::build::EirBuilder<'_, C>,
    ) -> Option<EirExpr>
    where
        C: crate::const_eval::ConstValueElaborator + ?Sized,
    {
        if emitter.static_type_name(&reset.ty) != Some("Reset") {
            return None;
        }
        let reset_domain = emitter.reset_domain(&reset.ty)?;
        self.unique_control("Clock", |var| {
            emitter.first_type_arg(&var.ty).and_then(MirTypeRef::path) == reset_domain.path()
        })
        .ok()
        .flatten()
    }

    pub(crate) fn reset_for_clock<C>(
        &self,
        selected: &EirExpr,
        emitter: &crate::eir::build::EirBuilder<'_, C>,
        span: Span,
    ) -> Result<Option<EirExpr>, crate::CompileError>
    where
        C: crate::const_eval::ConstValueElaborator + ?Sized,
    {
        let Some(clock) = self.vars.values().find(|var| {
            &var.code == selected && emitter.static_type_name(&var.ty) == Some("Clock")
        }) else {
            return Ok(None);
        };
        let clock_domain = emitter.first_type_arg(&clock.ty).and_then(MirTypeRef::path);
        self.unique_control("Reset", |var| {
            emitter.reset_domain(&var.ty).and_then(MirTypeRef::path) == clock_domain
        })
        .map_err(|(first, other)| {
            let clock = selected.fact_key();
            let message = format!("ambiguous reset for clock '{clock}': '{first}' and '{other}' are distinct reset sources; specify rst: explicitly");
            crate::CompileError::lowering_at(crate::EirError::InvalidFormat { message }, span)
        })
    }
}
