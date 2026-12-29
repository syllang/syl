use crate::{HwInstance, HwItem, HwOrigin, ParametricHwDesign, ParametricHwModule};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
};

/// A dependency-ordered view of the modules reachable from a hardware top.
///
/// Includes external interfaces for consumers that need to link implementations.
/// Open generates retain both arms and each loop body once. In-place expansions
/// contribute their remaining instances, never a dependency on the expanded cell.
#[derive(Debug)]
#[non_exhaustive]
pub struct HwSelection<'a> {
    top: &'a ParametricHwModule,
    modules: Vec<&'a ParametricHwModule>,
    names: Modules<'a>,
    memory_init_files: Vec<&'a str>,
}

impl<'a> HwSelection<'a> {
    /// The selected module. Ordinary top selection excludes extern cells.
    pub fn top(&self) -> &'a ParametricHwModule {
        self.top
    }

    /// Unique modules in dependency order, with the top last. Recursively
    /// generated modules appear once, regardless of parameter specialization.
    pub fn modules(&self) -> &[&'a ParametricHwModule] {
        &self.modules
    }

    /// Unique memory image paths in lexical order, exactly as declared.
    /// Includes every generated branch in the selected RTL, even when a later
    /// parameter specialization disables some memories. Does not open any files.
    pub fn memory_init_files(&self) -> &[&'a str] {
        &self.memory_init_files
    }

    /// Locate a declaration for an image diagnostic. Shared files use the
    /// first occurrence in dependency order, including generated declarations.
    pub fn memory_init_origin(&self, declared: &str) -> Option<&'a HwOrigin> {
        self.modules
            .iter()
            .flat_map(|module| module.leaf_items())
            .find_map(|(item, origin)| match item {
                HwItem::MemoryDecl {
                    init_file: Some(file),
                    ..
                } if file == declared => Some(origin),
                _ => None,
            })
    }

    /// Resolve an instance within the selection, checking its canonical identity.
    pub fn target(
        &self,
        instance: &HwInstance,
    ) -> Result<&'a ParametricHwModule, HwSelectionError> {
        resolve(&self.names, instance)
    }
}

type Modules<'a> = BTreeMap<&'a str, &'a ParametricHwModule>;

impl ParametricHwDesign {
    /// Select an emitted name, dotted canonical Syl path, or unique short name.
    ///
    /// Resolves instance edges without unrolling symbolic hardware. This is a
    /// structural query, so consumers still validate HWIR before lowering.
    /// Finiteness of recursive instantiation depends on concrete parameters
    /// and must be checked during specialization.
    pub fn select_top(&self, name: &str) -> Result<HwSelection<'_>, HwSelectionError> {
        self.resolve_top(name, false)
    }

    /// Resolve a top for a consumer that can provide an external implementation.
    /// This uses the same identity and dependency checks as [`Self::select_top`].
    /// The caller is responsible for binding an extern cell before executing it.
    pub fn select_top_including_extern(
        &self,
        name: &str,
    ) -> Result<HwSelection<'_>, HwSelectionError> {
        self.resolve_top(name, true)
    }

    fn resolve_top(
        &self,
        name: &str,
        allow_extern: bool,
    ) -> Result<HwSelection<'_>, HwSelectionError> {
        let index = self.module_index()?;
        let candidates = self
            .modules()
            .iter()
            .filter(|module| {
                !name.is_empty()
                    && (module.name() == name
                        || module
                            .canonical_path()
                            .last()
                            .is_some_and(|leaf| leaf == name)
                        || module
                            .canonical_path()
                            .iter()
                            .map(String::as_str)
                            .eq(name.split('.')))
            })
            .collect::<Vec<_>>();
        let top = match candidates.as_slice() {
            [] => return Err(HwSelectionError::UnknownTop { name: name.into() }),
            [module] if module.is_extern() && !allow_extern => {
                return Err(HwSelectionError::ExternTop { name: name.into() });
            }
            [module] => *module,
            _ => {
                let mut paths = candidates
                    .iter()
                    .map(|m| {
                        if m.canonical_path().is_empty() {
                            m.name().to_string()
                        } else {
                            m.canonical_path().join(".")
                        }
                    })
                    .collect::<Vec<_>>();
                paths.sort();
                return Err(HwSelectionError::AmbiguousTop {
                    name: name.into(),
                    paths,
                });
            }
        };

        // Iterative postorder keeps deep instance chains off the call stack.
        // Children are sorted by emitted name, independent of file load order.
        let mut names = Modules::new();
        let mut modules = Vec::new();
        let mut discovered = BTreeSet::new();
        let mut images = BTreeSet::new();
        let mut pending = vec![(top, false)];
        while let Some((module, visited)) = pending.pop() {
            if visited {
                names.insert(module.name(), module);
                modules.push(module);
            } else if discovered.insert(module.name()) {
                pending.push((module, true));
                let dependencies = dependencies(&index, module)?;
                images.extend(dependencies.images);
                pending.extend(
                    dependencies
                        .children
                        .into_values()
                        .rev()
                        .map(|child| (child, false)),
                );
            }
        }
        Ok(HwSelection {
            top,
            modules,
            names,
            memory_init_files: images.into_iter().collect(),
        })
    }

    /// Non-external modules unused by other modules, sorted by emitted
    /// name. A library or an in-place-only cell may itself be a root.
    pub fn root_modules(&self) -> Result<Vec<&ParametricHwModule>, HwSelectionError> {
        let index = self.module_index()?;
        let mut children = BTreeSet::new();
        for module in self.modules() {
            children.extend(
                dependencies(&index, module)?
                    .children
                    .into_keys()
                    .filter(|child| *child != module.name()),
            );
        }
        Ok(index
            .into_values()
            .filter(|module| !module.is_extern() && !children.contains(module.name()))
            .collect())
    }

    fn module_index(&self) -> Result<Modules<'_>, HwSelectionError> {
        let mut names = Modules::new();
        let mut paths = BTreeSet::new();
        for module in self.modules() {
            if names.insert(module.name(), module).is_some() {
                return Err(HwSelectionError::DuplicateModule {
                    name: module.name().into(),
                });
            }
            let path = module.canonical_path();
            if !path.is_empty() && !paths.insert(path) {
                return Err(HwSelectionError::DuplicateModule {
                    name: path.join("."),
                });
            }
        }
        Ok(names)
    }
}

fn resolve<'a>(
    names: &Modules<'a>,
    instance: &HwInstance,
) -> Result<&'a ParametricHwModule, HwSelectionError> {
    let target =
        names
            .get(instance.module())
            .copied()
            .ok_or_else(|| HwSelectionError::UnknownTarget {
                instance: instance.name().into(),
                target: instance.module().into(),
            })?;
    let path = instance.target_canonical_path();
    if !path.is_empty() && path != target.canonical_path() {
        return Err(HwSelectionError::MismatchedTarget {
            instance: instance.name().into(),
            target: instance.module().into(),
            path: path.join("."),
        });
    }
    Ok(target)
}

#[derive(Default)]
struct Dependencies<'a> {
    children: Modules<'a>,
    images: BTreeSet<&'a str>,
}

fn dependencies<'a>(
    names: &Modules<'a>,
    module: &'a ParametricHwModule,
) -> Result<Dependencies<'a>, HwSelectionError> {
    let mut found = Dependencies::default();
    for (item, _) in module.leaf_items() {
        match item {
            HwItem::Instance(instance) => {
                let target = resolve(names, instance)?;
                found.children.insert(target.name(), target);
            }
            HwItem::MemoryDecl {
                init_file: Some(file),
                ..
            } => {
                found.images.insert(file);
            }
            _ => {}
        }
    }
    Ok(found)
}

/// Failure to identify an unambiguous top or follow its instance edges.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HwSelectionError {
    UnknownTop {
        name: String,
    },
    AmbiguousTop {
        name: String,
        paths: Vec<String>,
    },
    ExternTop {
        name: String,
    },
    DuplicateModule {
        name: String,
    },
    UnknownTarget {
        instance: String,
        target: String,
    },
    MismatchedTarget {
        instance: String,
        target: String,
        path: String,
    },
}

impl fmt::Display for HwSelectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownTop { name } => write!(
                f,
                "unknown top module `{name}`. Expected a module name or a canonical Syl path"
            ),
            Self::AmbiguousTop { name, paths } => write!(
                f,
                "ambiguous top module `{name}`. Choose one of {}",
                paths.join(", ")
            ),
            Self::ExternTop { name } => {
                write!(f, "cannot select extern cell `{name}` as a hardware top")
            }
            Self::DuplicateModule { name } => {
                write!(f, "duplicate module name or canonical path `{name}`")
            }
            Self::UnknownTarget { instance, target } => {
                write!(f, "instance `{instance}` targets unknown module `{target}`")
            }
            Self::MismatchedTarget {
                instance,
                target,
                path,
            } => write!(
                f,
                "instance `{instance}` targets `{path}`, inconsistent with module `{target}`"
            ),
        }
    }
}
impl Error for HwSelectionError {}

#[cfg(test)]
mod tests;
