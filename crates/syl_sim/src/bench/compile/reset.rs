use super::{Binder, HwDirection, HwResetPolarity, PlanError, Result, SignalId, SimDesign};
use crate::{HwResetMode, Logic};
use std::collections::{BTreeMap, BTreeSet};

impl Binder<'_> {
    /// Link top resets to physical clocks through the same register and
    /// assertion domains that the reference executor samples. A matching
    /// declared domain also covers a purely combinational ready/valid cell.
    pub(super) fn bind_resets(&mut self, design: &SimDesign, sources: &[SignalId]) -> Result<()> {
        let inputs: BTreeMap<_, _> = self
            .ports
            .values()
            .filter(|p| p.direction == HwDirection::In)
            .map(|p| (p.id, *p))
            .collect();
        let mut consumers = vec![BTreeSet::new(); design.resets.len()];
        for reg in &design.regs {
            if let Some((reset, _)) = &reg.reset {
                consumers[reset.0].insert(sources[reg.clock.0]);
            }
        }
        for assertion in &design.assertions {
            if let Some(reset) = assertion.reset_mask {
                consumers[reset.0].insert(sources[assertion.clock.0]);
            }
        }
        for (reset, mut clocks) in design.resets.iter().zip(consumers) {
            let Some(&port) = inputs.get(&reset.signal) else {
                continue;
            };
            if clocks.is_empty() {
                for c in &self.clocks {
                    if design.clocks[c.domain.0].name == reset.name
                        && (reset.name.is_some() || self.clocks.len() == 1)
                    {
                        clocks.insert(c.port.id);
                    }
                }
            }
            let schedule = self
                .resets
                .iter()
                .find(|r| r.port.id == port.id && reset.mode == HwResetMode::Sync);
            if schedule.is_some() && clocks.is_empty() {
                return Err(PlanError::new(
                    format!("resets.{}", port.name),
                    "cannot identify a scheduled clock for synchronous reset, use an explicit drive",
                ));
            }
            let active = if reset.polarity == HwResetPolarity::ActiveHigh {
                Logic::One
            } else {
                Logic::Zero
            };
            for source in clocks {
                let Some(clock) = self.clocks.iter_mut().find(|c| c.port.id == source) else {
                    if schedule.is_some() {
                        return Err(PlanError::new(
                            format!("resets.{}", port.name),
                            "synchronous reset uses an unscheduled clock, use an explicit drive",
                        ));
                    }
                    continue;
                };
                if schedule.is_some_and(|r| clock.phase >= r.ticks) {
                    return Err(PlanError::new(
                        format!("resets.{}", port.name),
                        format!(
                            "synchronous reset ends before the first pulse of {}",
                            clock.port.name
                        ),
                    ));
                }
                clock.masks.push((port, active));
            }
        }
        Ok(())
    }
}
