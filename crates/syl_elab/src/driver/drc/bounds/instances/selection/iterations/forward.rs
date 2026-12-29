//! Map intervals in a child parameter back to the enclosing loop.
use super::{Budget, Plan};
use crate::{
    driver::drc::bounds::instances::concrete_parameters,
    eir::EirInstance,
    specialization::{Bindings, number},
};

pub(super) struct Forward<'a> {
    pub instance: &'a EirInstance,
    pub parameter: &'a str,
    pub offset: u64,
    pub scope: Bindings,
}

impl Budget<'_> {
    // Bound this analysis separately from replica evaluation. A deep chain
    // or repeated fanout must not consume all of the enclosing loop's visits.
    pub(super) fn follow(&mut self, plan: &mut Plan<'_>, depth: usize) -> bool {
        let mut complete = true;
        for edge in std::mem::take(&mut plan.forwarded) {
            if depth >= 32 || self.forward_work == 0 {
                return false;
            }
            let Some(module) = self.modules.get(edge.instance.module()) else {
                return false;
            };
            let Some(end) = plan.range.end.checked_add(edge.offset) else {
                return false;
            };
            let start = plan.range.start + edge.offset;
            let env = concrete_parameters(module, edge.instance.params(), &edge.scope);
            // A dependent default or some other varying argument needs
            // individual evaluation. Neither can be fixed at a sample.
            if env.len() + 1 != module.params().len() || env.contains_key(edge.parameter) {
                complete = false;
            }
            // Guards are not the only dependency. A varying object width
            // can change the answer inside an otherwise constant interval.
            if let Some(projections) = self.projections.get(module.name()) {
                complete &= projections.iter().all(|p| number(p.width, &env).is_ok());
            }
            let mut child = Plan::new(edge.parameter, &env, plan.offsets, start..end);
            complete &= child.scan(module.items());
            self.forward_work = self.forward_work.saturating_sub(child.cost);
            complete &= self.follow(&mut child, depth + 1);
            plan.offsets = child.offsets;
            plan.cuts.extend(
                child
                    .cuts
                    .into_iter()
                    .filter_map(|cut| cut.checked_sub(edge.offset)),
            );
        }
        complete
    }
}
