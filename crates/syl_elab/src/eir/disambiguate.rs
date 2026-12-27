use super::{EirItem, EirModule};
use std::collections::{BTreeMap, BTreeSet};

impl EirModule {
    pub(crate) fn disambiguate(mut modules: Vec<Self>) -> Vec<Self> {
        let mut counts = BTreeMap::new();
        for module in &modules {
            *counts.entry(module.name()).or_insert(0) += 1;
        }
        let mut names = BTreeMap::new();
        let mut occupied = BTreeSet::new();
        let mut candidates = BTreeMap::<String, Vec<Vec<String>>>::new();
        for module in &modules {
            let leaf = module.name();
            let unique = counts[leaf] == 1;
            let candidate = identifier(if unique {
                leaf.to_string()
            } else {
                module.canonical_path.join("__")
            });
            if module.is_extern() || (unique && candidate == leaf) {
                occupied.insert(leaf.to_owned());
                names.insert(module.canonical_path.clone(), leaf.to_owned());
            } else {
                candidates
                    .entry(candidate)
                    .or_default()
                    .push(module.canonical_path.clone());
            }
        }
        let mut collisions = Vec::new();
        for (candidate, mut paths) in candidates {
            if paths.len() == 1 && occupied.insert(candidate.clone()) {
                names.insert(paths.pop().unwrap(), candidate);
            } else {
                paths.sort();
                collisions.push((candidate, paths));
            }
        }
        for (candidate, paths) in collisions {
            for path in paths {
                let hash = path.join("\0").bytes().fold(0xcbf29ce484222325u64, |h, b| {
                    (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
                }) as u32;
                let base = format!("{candidate}__h{hash:08x}");
                let mut name = base.clone();
                let mut index = 0;
                while !occupied.insert(name.clone()) {
                    index += 1;
                    name = format!("{base}_{index}");
                }
                names.insert(path, name);
            }
        }
        for module in &mut modules {
            module.name.clone_from(&names[&module.canonical_path]);
            rewrite(&mut module.items, &names);
        }
        modules
    }
}

fn identifier(name: String) -> String {
    let clean = name.replace(|c: char| !(c.is_ascii_alphanumeric() || c == '_'), "_");
    if !syl_sv_names::is_simple_identifier(&clean) {
        format!("syl_{clean}")
    } else {
        clean
    }
}

fn rewrite(items: &mut [EirItem], names: &BTreeMap<Vec<String>, String>) {
    for item in items {
        match item {
            EirItem::Instance(instance) => {
                if let Some(name) = names.get(instance.target_canonical_path()) {
                    instance.module.clone_from(name);
                }
            }
            EirItem::CellExpansion(expansion) => rewrite(&mut expansion.items, names),
            EirItem::SymbolicStaticFor { items, .. } => rewrite(items, names),
            EirItem::SymbolicStaticIf {
                then_items,
                else_items,
                ..
            } => {
                rewrite(then_items, names);
                rewrite(else_items, names);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "disambiguate_tests.rs"]
mod tests;
