//! Bind identifiers recorded by the SV printer to declarations in HWIR.
//! Lookup is scoped by module and generate labels so reordering declarations,
//! introducing temporaries and enabling comments do not perturb attribution.

use crate::{
    CompileError, EmitOptions, SourceLocationLookup, SystemVerilogBackend, sv_ir::SvModule,
};
use std::collections::BTreeMap;
use syl_hw::{HwItem, HwOrigin, ParametricHwDesign, ParametricHwItem, ParametricHwModule};

/// A single SystemVerilog source string and its per-module identifier maps.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EmittedSvSource {
    content: String,
    modules: Vec<SvModuleMap>,
}

impl EmittedSvSource {
    pub fn content(&self) -> &str {
        &self.content
    }

    /// All offsets refer to the complete source string.
    pub fn modules(&self) -> &[SvModuleMap] {
        &self.modules
    }
}

/// Generated declarations for one module definition.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SvModuleMap {
    template_of: Option<String>,
    name: String,
    canonical_path: Vec<String>,
    symbols: Vec<SvSymbol>,
}

impl SvModuleMap {
    pub fn module_name(&self) -> &str {
        &self.name
    }
    pub fn canonical_path(&self) -> &[String] {
        &self.canonical_path
    }
    /// Declarations in printed order, including generated scopes.
    pub fn symbols(&self) -> &[SvSymbol] {
        &self.symbols
    }

    pub(super) fn bind(&mut self, hardware: &Modules<'_>) {
        let module = hardware[self.template_of.as_deref().unwrap_or(&self.name)];
        let ports = module
            .ports()
            .iter()
            .map(|p| (p.name(), p))
            .collect::<BTreeMap<_, _>>();
        let declarations = Declarations::index(module.items());
        for symbol in &mut self.symbols {
            match symbol.kind {
                "module" => {
                    symbol.origin = module.origin().cloned();
                    symbol.source_name = module.canonical_path().last().cloned();
                }
                "port" => {
                    let port = ports[symbol.name.as_str()];
                    symbol.origin = port.origin().cloned();
                    symbol.source_name = Some(port.source_name().into());
                }
                "parameter" => symbol.source_name = Some(symbol.name.clone()),
                "temporary" => {}
                _ => {
                    if let Some(item) = declarations.lookup(&symbol.scope, &symbol.name) {
                        symbol.bind(item, hardware);
                    }
                }
            }
        }
    }
}

/// A declaration identifier and its Syl provenance when available.
///
/// Byte offsets are half-open and UTF-8, relative to the exact emitted text.
/// Widths are symbolic expressions until the module is specialized.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SvSymbol {
    kind: &'static str,
    name: String,
    scope: Vec<String>,
    start_byte: usize,
    origin: Option<HwOrigin>,
    source_name: Option<String>,
    pub(super) width: Option<String>,
    pub(super) depth: Option<String>,
    pub(super) direction: Option<&'static str>,
    pub(super) target: Option<String>,
    target_canonical_path: Vec<String>,
    external: bool,
}

impl SvSymbol {
    /// One of module, parameter, port, localparam, signal, register, memory,
    /// instance, genvar, generate or temporary.
    pub fn kind(&self) -> &'static str {
        self.kind
    }
    /// Exact SystemVerilog identifier, without generate scopes.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Enclosing generate labels in outermost-first order, before unrolling.
    pub fn scope(&self) -> &[String] {
        &self.scope
    }
    pub fn start_byte(&self) -> usize {
        self.start_byte
    }
    pub fn end_byte(&self) -> usize {
        self.start_byte + self.name.len()
    }
    /// Source binding before flattening or in-place expansion, if known.
    pub fn source_name(&self) -> Option<&str> {
        self.source_name.as_deref()
    }
    pub fn origin(&self) -> Option<&HwOrigin> {
        self.origin.as_ref()
    }
    /// Packed bit width, or element width for unpacked memories.
    pub fn width(&self) -> Option<&str> {
        self.width.as_deref()
    }
    /// Unpacked memory element count.
    pub fn depth(&self) -> Option<&str> {
        self.depth.as_deref()
    }
    /// SystemVerilog port direction.
    pub fn direction(&self) -> Option<&'static str> {
        self.direction
    }
    /// Emitted module name for an instance.
    pub fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }
    /// Canonical Syl path of an instance's target, empty if unavailable.
    pub fn target_canonical_path(&self) -> &[String] {
        &self.target_canonical_path
    }
    /// True for an instance that must be linked to an external implementation.
    pub fn is_external_target(&self) -> bool {
        self.external
    }

    fn bind(&mut self, item: &ParametricHwItem, hardware: &Modules<'_>) {
        let origin = item.origin();
        self.origin = Some(origin.clone());
        let ParametricHwItem::Core { item, .. } = item else {
            return;
        };
        let physical = if let HwItem::Instance(instance) = item {
            let target = hardware[instance.module()];
            self.target_canonical_path = target.canonical_path().to_vec();
            self.external = target.is_extern();
            instance.source_name()
        } else {
            &self.name
        };
        let local = origin
            .expansion_stack()
            .last()
            .and_then(|frame| physical.strip_prefix(frame.instance()))
            .and_then(|suffix| suffix.strip_prefix('_'))
            .unwrap_or(physical);
        self.source_name = Some(origin.source_field().unwrap_or(local).into());
    }
}

pub(super) type Modules<'a> = BTreeMap<&'a str, &'a ParametricHwModule>;

pub(super) fn by_name(hwir: &ParametricHwDesign) -> Modules<'_> {
    hwir.modules()
        .iter()
        .map(|module| (module.name(), module))
        .collect()
}

#[derive(Default)]
struct Declarations<'a> {
    items: BTreeMap<String, &'a ParametricHwItem>,
    scopes: BTreeMap<String, Self>,
}

impl<'a> Declarations<'a> {
    fn index(items: &'a [ParametricHwItem]) -> Self {
        let mut index = Self::default();
        for item in items {
            let name = match item {
                ParametricHwItem::Core { item, .. } => match item {
                    HwItem::StaticParam { name, .. }
                    | HwItem::SignalDecl { name, .. }
                    | HwItem::ControlSignalDecl { name, .. }
                    | HwItem::StorageDecl { name, .. }
                    | HwItem::MemoryDecl { name, .. } => name.as_str(),
                    HwItem::Instance(instance) => instance.name(),
                    _ => continue,
                },
                ParametricHwItem::StaticIf {
                    label,
                    then_items,
                    else_items,
                    ..
                } => {
                    index.scopes.insert(label.clone(), Self::index(then_items));
                    if !else_items.is_empty() {
                        let other = generate_else_label(label);
                        index.scopes.insert(other.clone(), Self::index(else_items));
                        index.items.insert(other, item);
                    }
                    label
                }
                ParametricHwItem::StaticFor {
                    label,
                    index: genvar,
                    items,
                    ..
                } => {
                    index.scopes.insert(label.clone(), Self::index(items));
                    index.items.insert(genvar.clone(), item);
                    label
                }
                _ => continue,
            };
            index.items.insert(name.into(), item);
        }
        index
    }

    fn lookup(&self, scope: &[String], name: &str) -> Option<&'a ParametricHwItem> {
        let mut current = self;
        for label in scope {
            current = current.scopes.get(label)?;
        }
        current.items.get(name).copied()
    }
}

/// The SystemVerilog scope of the false branch of a conditional generate.
/// Pass the corresponding HWIR label, which names the true branch.
pub fn generate_else_label(label: &str) -> String {
    format!("{label}_else")
}

#[derive(Default)]
pub(super) struct Recorder {
    pub(super) modules: Vec<SvModuleMap>,
    pub(super) scope: Vec<String>,
    pending_wires: Vec<SvSymbol>,
}

impl Recorder {
    pub(super) fn module(&mut self, module: &SvModule) {
        self.modules.push(SvModuleMap {
            template_of: module.template_of.clone(),
            name: module.name.clone(),
            canonical_path: module.canonical_path.clone(),
            symbols: vec![],
        });
    }

    fn symbol(&self, kind: &'static str, name: &str, start_byte: usize) -> SvSymbol {
        SvSymbol {
            kind,
            name: name.into(),
            scope: self.scope.clone(),
            start_byte,
            origin: None,
            source_name: None,
            width: None,
            depth: None,
            direction: None,
            target: None,
            target_canonical_path: Vec::new(),
            external: false,
        }
    }

    /// Select wires are printed into a separate buffer until the item is complete.
    pub(super) fn wire(&mut self, name: &str, start_byte: usize, width: String) {
        let mut symbol = self.symbol("temporary", name, start_byte);
        symbol.width = Some(width);
        self.pending_wires.push(symbol);
    }

    /// Insert wires in their final generate scope, shifting previously recorded
    /// identifiers of this item only. A nested item leaves outer wires pending.
    pub(super) fn prepend_wires(&mut self, start_byte: usize, bytes: std::ops::Range<usize>) {
        let symbols = &mut self.modules.last_mut().expect("module before item").symbols;
        let at = symbols.partition_point(|s| s.start_byte < start_byte);
        for symbol in &mut symbols[at..] {
            symbol.start_byte += bytes.len();
        }
        let first = self
            .pending_wires
            .partition_point(|s| s.start_byte < bytes.start);
        let wires = self.pending_wires.drain(first..).map(|mut wire| {
            wire.start_byte = start_byte + (wire.start_byte - bytes.start);
            wire
        });
        symbols.splice(at..at, wires);
    }

    pub(super) fn declare(
        &mut self,
        kind: &'static str,
        name: &str,
        start_byte: usize,
        decorate: impl FnOnce(&mut SvSymbol),
    ) {
        let mut symbol = self.symbol(kind, name, start_byte);
        decorate(&mut symbol);
        self.modules
            .last_mut()
            .expect("module before identifier")
            .symbols
            .push(symbol);
    }
}

impl SystemVerilogBackend {
    /// Emit a single source with exact declaration offsets. Pass a top selector
    /// to restrict emission to its dependencies or `None` for the whole design.
    pub fn emit_mapped_with_options(
        &self,
        hwir: &ParametricHwDesign,
        top: Option<&str>,
        options: &EmitOptions,
        lookup: Option<&dyn SourceLocationLookup>,
    ) -> Result<EmittedSvSource, CompileError> {
        let mut recorder = Recorder::default();
        let design = self.compile_sv_design(hwir, top, options.source_comments, lookup)?;
        let content = Self::emit_text(&design, options.header_comment, Some(&mut recorder))?;
        let hardware = by_name(hwir);
        for module in &mut recorder.modules {
            module.bind(&hardware);
        }
        Ok(EmittedSvSource {
            content,
            modules: recorder.modules,
        })
    }
}

#[cfg(test)]
mod tests;
