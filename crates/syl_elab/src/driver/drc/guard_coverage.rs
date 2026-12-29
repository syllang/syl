use crate::eir::{EirGuard, EirGuardFrame, EirGuardLabel};
use std::collections::BTreeMap;

/// Checks whether a set of guards covers all possible execution paths.
///
/// **How coverage works:** A set of guards is exhaustive if either:
/// 1. Any single guard in the set is an unconditional path (empty frames).
/// 2. The set contains an **exhaustive if-split**: for some label `L`,
///    both the `IfThen(L)` and `IfElse(L)` branches have their own covering
///    sets of *residual* frames (the frames after removing the split frame).
///
/// **Residual framing:** `covers_under` strips a common context prefix from
/// each guard before checking coverage. If a drive guard `[A, B, C]` is
/// checked under context `[A, B]`, the residual is `[C]`. This allows checking
/// whether a set of inner-scope drives covers all paths within that outer scope.
#[non_exhaustive]
pub(super) struct GuardCoverage<'a> {
    guards: Vec<&'a EirGuard>,
}

impl<'a> GuardCoverage<'a> {
    pub(super) fn new() -> Self {
        Self { guards: Vec::new() }
    }

    pub(super) fn add(&mut self, guard: &'a EirGuard) {
        self.guards.push(guard);
    }

    pub(super) fn covers_unconditionally(&self) -> bool {
        let frames = self.guards.iter().map(|guard| guard.frames()).collect();
        paths_cover(frames, frame_choice)
    }

    pub(super) fn covers_under(&self, context: &EirGuard) -> bool {
        let mut frames = Vec::new();
        for guard in &self.guards {
            if let Some(residual) =
                GuardFrameRelation::new(guard.frames(), context.frames()).residual()
            {
                frames.push(residual);
            }
        }
        paths_cover(frames, frame_choice)
    }
}

#[non_exhaustive]
struct GuardFrameRelation<'a> {
    drive: &'a [EirGuardFrame],
    context: &'a [EirGuardFrame],
}

impl<'a> GuardFrameRelation<'a> {
    fn new(drive: &'a [EirGuardFrame], context: &'a [EirGuardFrame]) -> Self {
        Self { drive, context }
    }

    fn residual(&self) -> Option<&'a [EirGuardFrame]> {
        if let Some(residual) = self.drive.strip_prefix(self.context) {
            return Some(residual);
        }
        if self.context.starts_with(self.drive) {
            return Some(&[]);
        }
        None
    }
}

fn frame_choice(frame: &EirGuardFrame) -> Option<(&EirGuardLabel, bool)> {
    match frame {
        EirGuardFrame::IfThen { label } => Some((label, true)),
        EirGuardFrame::IfElse { label } => Some((label, false)),
        EirGuardFrame::Loop { .. } => None,
    }
}

/// Group each split only below its common prefix. Consumers can supply a
/// resolved predicate instead of the source label when the projection proves
/// two separately written conditions refer to the same decision.
pub(super) fn paths_cover<'a, F, K: Ord + 'a>(
    paths: Vec<&'a [F]>,
    choice: impl Fn(&'a F) -> Option<(&'a K, bool)> + Copy,
) -> bool {
    let mut splits = BTreeMap::<&K, [Vec<&[F]>; 2]>::new();
    for path in paths {
        let Some((head, tail)) = path.split_first() else {
            return true;
        };
        if let Some((key, positive)) = choice(head) {
            splits.entry(key).or_default()[usize::from(positive)].push(tail);
        }
    }
    splits.into_values().any(|[no, yes]| {
        !no.is_empty() && !yes.is_empty() && paths_cover(no, choice) && paths_cover(yes, choice)
    })
}
