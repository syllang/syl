//! Two entry points share the same value versions, input shadows and dirty
//! bitmap. A request pass consumes only a predecessor-closed set Q. All other
//! dirty bits, including those produced during that pass, survive into the
//! next settle. A full pass can also run directly or after several requests.
use super::*;
use std::collections::BTreeSet;

pub(super) struct Schedule {
    pub request: bool,
    pub served: Vec<u64>,
    profile: Option<Profile>,
}

#[derive(Clone, Copy)]
struct Profile {
    seen: usize,
    counters: usize,
    sizes: [usize; 3],
}

pub(super) fn closure(plan: &plan::Plan, requests: &[u64]) -> Vec<u64> {
    // Dynamic wakeups omit inbound edges of mandatory groups. Use actual
    // loads instead: in particular, an indexed RAM read needs its address
    // producers even though the read itself executes unconditionally.
    // Each stored version has a unique physical word, including recycled
    // scratch and intermediate definitions of a partially published word.
    let mut need: BTreeSet<_> = requests
        .iter()
        .enumerate()
        .filter_map(|(slot, &mask)| (mask != 0).then_some(slot))
        .collect();
    let mut q = vec![0; plan.groups.len().div_ceil(64)];
    for (index, group) in plan.groups.iter().enumerate().rev() {
        if group.stores.values().any(|out| need.contains(&out.storage)) {
            q[index / 64] |= 1 << (index % 64);
            need.extend(group.loads.iter().map(|&(_, storage)| storage));
        }
    }
    q
}

pub(super) fn schedules(
    plan: &plan::Plan,
    requests: &[u64],
    count: bool,
) -> Result<(Schedule, Schedule, usize), RuntimeError> {
    let q = closure(plan, requests);
    let seen = plan.ready + 1;
    let counters = seen + q.len();
    let end = if count { counters + 6 } else { seen };
    if end > i32::MAX as usize / 8 {
        return Err(invalid("pending counters exceed native displacement"));
    }
    let profile = count.then(|| Profile {
        seen,
        counters,
        sizes: [
            plan.groups.len(),
            q.iter().map(|word| word.count_ones() as usize).sum(),
            plan.groups.iter().filter(|group| group.mandatory).count(),
        ],
    });
    let full = Schedule {
        request: false,
        served: vec![!0; q.len()],
        profile,
    };
    let request = Schedule {
        request: true,
        served: q,
        profile,
    };
    Ok((request, full, end))
}

impl Schedule {
    pub fn record_sizes(&self, frame: &mut Frame) {
        if let Some(profile) = self.profile {
            for (index, size) in profile.sizes.into_iter().enumerate() {
                let size = frame.imm(size as u64);
                frame.store(profile.counters + index, size);
            }
        }
    }

    pub fn record_run(&self, frame: &mut Frame, word: usize, bit: usize) {
        let Some(profile) = self.profile else { return };
        let index = profile.counters + if self.request { 3 } else { 4 };
        let count = load(frame, index);
        let count = frame.b.ins().iadd_imm(count, 1);
        frame.store(index, count);
        let seen = load(frame, profile.seen + word);
        if self.request {
            let seen = frame.b.ins().bor_imm(seen, 1i64 << bit);
            frame.store(profile.seen + word, seen);
        } else {
            let repeated = frame.b.ins().band_imm(seen, 1i64 << bit);
            let count = load(frame, profile.counters + 5);
            let next = frame.b.ins().iadd_imm(count, 1);
            let count = frame.b.ins().select(repeated, next, count);
            frame.store(profile.counters + 5, count);
        }
    }

    pub fn finish_word(&self, frame: &mut Frame, dirty: usize, word: usize, zero: Value) {
        // A forward-only edge cannot awaken an already served producer.
        // Reload after all stores so deferred same-word fanout is retained.
        if self.request {
            let flags = load(frame, dirty + word);
            let deferred = frame.b.ins().band_imm(flags, !self.served[word] as i64);
            frame.store(dirty + word, deferred);
        } else {
            frame.store(dirty + word, zero);
            if let Some(profile) = self.profile {
                frame.store(profile.seen + word, zero);
            }
        }
    }
}
