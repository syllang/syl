use std::{cell::RefCell, collections::BTreeMap};
use syl_hir::{DefId, HirDesign, HirExprNode, resolution::HirResolution};

/// Resolve value aliases within one design. Type checking still uses each
/// alias's own declaration, which can give a literal a hardware type.
#[derive(Default)]
pub(crate) struct ConstAliases(RefCell<BTreeMap<DefId, Option<DefId>>>);

impl ConstAliases {
    pub(crate) fn target(&self, hir: &HirDesign, mut def: DefId) -> Option<DefId> {
        let mut aliases = self.0.borrow_mut();
        let mut path = Vec::new();
        let target = loop {
            if let Some(target) = aliases.get(&def) {
                break *target;
            }
            let Some(item) = hir.consts().get(&def) else {
                break None;
            };
            let mut value = &item.value;
            while let HirExprNode::Group(inner) = &value.node {
                value = inner;
            }
            if matches!(value.node, HirExprNode::Ident(_))
                && let Some(HirResolution::Def(next)) = hir.expr_resolutions().get(&value.id())
            {
                // A second visit to a pending alias denotes a cycle.
                aliases.insert(def, None);
                path.push(def);
                def = *next;
            } else {
                break Some(def);
            }
        };
        for alias in path {
            aliases.insert(alias, target);
        }
        target
    }
}
