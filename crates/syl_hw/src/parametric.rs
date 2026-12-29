use crate::{HwExpr, HwItem, HwOrigin, HwParam, HwPort};

/// Concrete value of a generic hardware parameter.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum ParamValue {
    Nat(u64),
    Bool(bool),
}

/// Backend-facing hardware IR root produced by elaboration.
///
/// Structurally similar to [`HwDesign`](crate::HwDesign) (an ordered list of
/// modules), but each item is a [`ParametricHwItem`] that:
/// - keeps a per-item [`HwOrigin`] — the source span of the construct that
///   produced it, plus the elaboration expansion stack (which cell
///   instantiations nested to create it); and
/// - can still contain open static structure (`StaticIf` / `StaticFor`) rather
///   than only fully flattened core hardware items.
///
/// # Main usage flow
///
/// ```text
///  HardwareCompiler::compile_tir / ElaborationOutput::hwir
///              |
///              v
///    +---------------------+
///    | ParametricHwDesign  |   modules: [ParametricHwModule]
///    +----------+----------+
///               |
///     +---------+------------------+
///     |                            |
///     v                            v
///  HwValidator::validate    HwNormalizer::normalize
///  Ok(()) | Report          NormalizedParametricHwDesign
///                                      |
///                                      v
///                         SystemVerilogBackend::emit / debug_dump
///                                      |
///                                      v
///                              SystemVerilog text
/// ```
///
/// Emitters should normalize/validate before lowering; construction via
/// [`ParametricHwDesign::new`] is also used in unit tests that build HWIR
/// directly.
#[derive(Debug)]
#[non_exhaustive]
pub struct ParametricHwDesign {
    modules: Vec<ParametricHwModule>,
}

impl ParametricHwDesign {
    pub fn new(modules: Vec<ParametricHwModule>) -> Self {
        Self { modules }
    }

    /// Returns a summary string for debugging.
    pub fn debug_dump(&self) -> String {
        let modules = self
            .modules
            .iter()
            .map(|module| module.name().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        format!("hwir modules={} [{}]", self.modules.len(), modules,)
    }

    /// Borrow the memory image paths in declaration order across every module.
    ///
    /// Visits both alternatives of each static conditional and each loop body
    /// once. Paths are returned as declared, including repeated references.
    pub fn memory_init_files(&self) -> impl Iterator<Item = &str> {
        self.modules
            .iter()
            .flat_map(ParametricHwModule::leaf_items)
            .filter_map(|(item, _)| match item {
                HwItem::MemoryDecl { init_file, .. } => init_file.as_deref(),
                _ => None,
            })
    }

    /// Returns all modules in this design.
    pub fn modules(&self) -> &[ParametricHwModule] {
        &self.modules
    }
}

/// A module in a [`ParametricHwDesign`]: name, params, ports, and items.
///
/// Unlike [`HwModule`](crate::HwModule), items are [`ParametricHwItem`]s, each
/// carrying its own [`HwOrigin`] and optional static if/for structure.
#[derive(Debug)]
#[non_exhaustive]
pub struct ParametricHwModule {
    is_extern: bool,
    canonical_path: Vec<String>,
    origin: Option<HwOrigin>,
    doc: Option<String>,
    name: String,
    params: Vec<HwParam>,
    ports: Vec<HwPort>,
    items: Vec<ParametricHwItem>,
}

impl ParametricHwModule {
    pub fn new(
        name: impl Into<String>,
        params: Vec<HwParam>,
        ports: Vec<HwPort>,
        items: Vec<ParametricHwItem>,
    ) -> Self {
        Self {
            canonical_path: Vec::new(),
            is_extern: false,
            origin: None,
            doc: None,
            name: name.into(),
            params,
            ports,
            items,
        }
    }

    pub fn with_extern(mut self, is_extern: bool) -> Self {
        self.is_extern = is_extern;
        self
    }

    pub fn is_extern(&self) -> bool {
        self.is_extern
    }

    pub fn with_doc(mut self, doc: Option<String>) -> Self {
        self.doc = doc;
        self
    }

    pub fn doc(&self) -> Option<&str> {
        self.doc.as_deref()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn params(&self) -> &[HwParam] {
        &self.params
    }

    pub fn ports(&self) -> &[HwPort] {
        &self.ports
    }

    pub fn items(&self) -> &[ParametricHwItem] {
        &self.items
    }

    /// Visit hardware leaves under both parametric and core generate constructs.
    /// Traverse ordinary flat modules without allocating a work list.
    pub(crate) fn leaf_items(&self) -> impl Iterator<Item = (&HwItem, &HwOrigin)> {
        let mut roots = self.items.iter();
        let mut pending = Vec::new();
        let mut core = Vec::new();
        std::iter::from_fn(move || {
            loop {
                let (item, origin) = if let Some(item) = core.pop() {
                    item
                } else {
                    match pending.pop().or_else(|| roots.next())? {
                        ParametricHwItem::Core { item, origin } => (item, origin),
                        ParametricHwItem::StaticIf {
                            then_items,
                            else_items,
                            ..
                        } => {
                            pending.extend(then_items.iter().chain(else_items).rev());
                            continue;
                        }
                        ParametricHwItem::StaticFor { items, .. } => {
                            pending.extend(items.iter().rev());
                            continue;
                        }
                    }
                };
                match item {
                    HwItem::StaticIf {
                        then_items,
                        else_items,
                        ..
                    } => {
                        core.extend(
                            then_items
                                .iter()
                                .chain(else_items)
                                .rev()
                                .map(|i| (i, origin)),
                        );
                    }
                    HwItem::StaticFor { items, .. } => {
                        core.extend(items.iter().rev().map(|i| (i, origin)))
                    }
                    _ => return Some((item, origin)),
                }
            }
        })
    }

    pub fn with_canonical_path(mut self, path: Vec<String>) -> Self {
        self.canonical_path = path;
        self
    }
    pub fn canonical_path(&self) -> &[String] {
        &self.canonical_path
    }
    pub fn with_origin(mut self, origin: Option<HwOrigin>) -> Self {
        self.origin = origin;
        self
    }
    pub fn origin(&self) -> Option<&HwOrigin> {
        self.origin.as_ref()
    }
}

/// One item inside a [`ParametricHwModule`].
///
/// Every variant carries an [`HwOrigin`]:
/// - **span** — source file and byte range of the Syl construct that produced
///   this item; and
/// - **expansion stack** — nested cell instantiations (callable + instance
///   names and their spans) that were active when elaboration created it.
///
/// That origin is a construction-time snapshot (see [`HwOrigin`]); it is not
/// updated if later outer expansions appear elsewhere in the pipeline.
///
/// Variants also retain static elaboration structure that has not yet been
/// fully expanded into core hardware:
#[derive(Debug)]
#[non_exhaustive]
pub enum ParametricHwItem {
    /// Core hardware node ([`HwItem`]) plus the origin of that node.
    Core { item: HwItem, origin: HwOrigin },
    /// Compile-time conditional: `if (cond) { then_items } else { else_items }`.
    StaticIf {
        cond: HwExpr,
        label: String,
        then_items: Vec<ParametricHwItem>,
        else_items: Vec<ParametricHwItem>,
        origin: HwOrigin,
    },
    /// Compile-time replication: `for index in start..end { items }`.
    StaticFor {
        index: String,
        start: HwExpr,
        end: HwExpr,
        label: String,
        items: Vec<ParametricHwItem>,
        origin: HwOrigin,
    },
}

impl ParametricHwItem {
    pub fn core(item: HwItem, origin: HwOrigin) -> Self {
        Self::Core { item, origin }
    }

    pub fn origin(&self) -> &HwOrigin {
        match self {
            Self::Core { origin, .. }
            | Self::StaticIf { origin, .. }
            | Self::StaticFor { origin, .. } => origin,
        }
    }
}

#[cfg(test)]
mod tests;
