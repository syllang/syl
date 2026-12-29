//! Resolve physical paths against the generated declaration index. Generate
//! loops have concrete VCD indices and one unindexed definition in the RTL.
use super::{Result, error};
use crate::{
    cli_error,
    source_map::{Range, RtlMap},
};
use serde::Serialize;
use std::{collections::BTreeMap, fs::File, io::BufReader, path::Path};
use syl_session::{AnalysisSnapshot, instance::InstanceMode};
use syl_sim::{GenerateScope, PhysicalBinding, PhysicalBindings, SimDesign, SimSignal};

/// Read only the explicitly requested map. Generated file paths are metadata
/// and must be checked against their content digests by the navigating client.
pub(super) fn load(path: &Path, top: &str, snapshot: &AnalysisSnapshot) -> Result<RtlMap> {
    let fail = |message: String| cli_error("E_TRACE_MAP", format!("{}: {message}", path.display()));
    let file = File::open(path).map_err(|err| fail(err.to_string()))?;
    let map: RtlMap =
        serde_json::from_reader(BufReader::new(file)).map_err(|err| fail(err.to_string()))?;
    if let Some(selected) = &map.top
        && selected != top
    {
        return Err(fail(format!(
            "source map is for {selected}, expected {top}"
        )));
    }
    map.validate(snapshot).map_err(fail)?;
    Ok(map)
}

#[derive(Serialize)]
pub(super) struct Rtl {
    pub path: String,
    pub file: Option<String>,
    pub uri: Option<String>,
    pub range: Range,
    byte_start: usize,
    byte_end: usize,
    sha256: String,
}

#[derive(Clone, Copy)]
struct SymbolId {
    module: usize,
    symbol: usize,
}

/// Keep only coordinates for unselected signals. Multiple instances share a
/// declaration range while preserving their own fully qualified VCD paths.
pub(super) struct Binding {
    pub path: String,
    symbol: Option<SymbolId>,
}

impl Binding {
    pub fn location(&self, map: &RtlMap) -> Option<Rtl> {
        let id = self.symbol?;
        let module = &map.modules[id.module];
        let generated = &module.symbols[id.symbol].generated;
        Some(Rtl {
            path: self.path.clone(),
            file: module.file.clone(),
            uri: generated.uri.clone(),
            range: generated.range,
            byte_start: generated.start_byte,
            byte_end: generated.end_byte,
            sha256: module.sha256.clone(),
        })
    }
}

type Key<'a> = (bool, &'a [String], &'a [String], &'a str);

pub(super) struct Index<'a> {
    design: &'a SimDesign,
    instances: Vec<String>,
    concrete: bool,
    symbols: BTreeMap<Key<'a>, SymbolId>,
}

impl<'a> Index<'a> {
    pub fn new(
        design: &'a SimDesign,
        bindings: &PhysicalBindings,
        map: Option<&'a RtlMap>,
    ) -> Result<Self> {
        let mut instances = Vec::<String>::with_capacity(bindings.instances.len());
        for (instance, physical) in design.instances.iter().zip(&bindings.instances) {
            let parent = instance
                .parent
                .map(|id| instances[id.0].as_str())
                .unwrap_or_default();
            instances.push(scoped_name(parent, physical)?.0);
        }
        let mut symbols = BTreeMap::new();
        let concrete = map.is_some_and(|m| m.mode == InstanceMode::Concrete);
        if let Some(map) = map {
            if concrete
                && design.families[design.instances[0].template.0].parameters != map.parameters
            {
                return Err(cli_error(
                    "E_TRACE_MAP",
                    "source map parameters differ from the selected design",
                ));
            }
            for (i, module) in map.modules.iter().enumerate() {
                for (j, symbol) in module.symbols.iter().enumerate() {
                    if !matches!(symbol.kind.as_str(), "port" | "register" | "signal") {
                        continue;
                    }
                    // A recursive concrete root and the private template
                    // for nested calls share the same canonical Syl path.
                    let key = (
                        concrete && map.top.as_ref() == Some(&module.name),
                        module.canonical_path.as_slice(),
                        symbol.scope.as_slice(),
                        symbol.name.as_str(),
                    );
                    if symbols
                        .insert(
                            key,
                            SymbolId {
                                module: i,
                                symbol: j,
                            },
                        )
                        .is_some()
                    {
                        return Err(cli_error(
                            "E_TRACE_MAP",
                            format!("ambiguous generated signal {}.{}", module.name, symbol.name),
                        ));
                    }
                }
            }
        }
        Ok(Self {
            design,
            instances,
            concrete,
            symbols,
        })
    }

    pub fn signal(&self, signal: &SimSignal, binding: &PhysicalBinding) -> Result<Binding> {
        let id = signal.source.instance.0;
        let (path, labels) = scoped_name(&self.instances[id], binding)?;
        let instance = &self.design.instances[id];
        let family = &self.design.families[instance.template.0];
        let key = (
            self.concrete && id == 0,
            family.module.as_slice(),
            labels.as_slice(),
            binding.name.as_str(),
        );
        let symbol = self.symbols.get(&key).copied();
        Ok(Binding { path, symbol })
    }
}

fn scoped_name(parent: &str, physical: &PhysicalBinding) -> Result<(String, Vec<String>)> {
    let mut path = parent.to_string();
    let mut labels = Vec::with_capacity(physical.scopes.len());
    for scope in &physical.scopes {
        let (name, iteration) = match scope {
            GenerateScope::Conditional { label, then_branch } => {
                let name = if *then_branch {
                    label.clone()
                } else {
                    syl_emit::generate_else_label(label)
                };
                (name, None)
            }
            GenerateScope::Iteration { label, index, .. } => (label.clone(), Some(*index)),
            _ => return Err(error("unsupported generated hierarchy")),
        };
        path.push('.');
        path.push_str(&name);
        if let Some(index) = iteration {
            path.push_str(&format!("[{index}]"));
        }
        labels.push(name);
    }
    if !path.is_empty() {
        path.push('.');
    }
    path.push_str(&physical.name);
    Ok((path, labels))
}
