use super::{Model, Result, Sample, located};
use std::collections::BTreeMap;
use syl_sim::{HwDirection, SignalId, SimDesign, Simulator, Value};

pub(super) struct Reference {
    model: Model,
    // Supply the stimulus drive to the reference, never the DUT's resolved
    // inout value. The latter is one of the outputs under comparison.
    pins: BTreeMap<SignalId, Value>,
}

impl Reference {
    pub fn new(model: Model, design: &SimDesign) -> Self {
        let pins = design
            .top_ports()
            .iter()
            .filter(|p| p.direction == HwDirection::InOut)
            .map(|p| (p.signal, Value::z(design.signal(p.signal).width)))
            .collect();
        Self { model, pins }
    }

    pub fn driven(&mut self, id: SignalId, value: &Value) {
        if let Some(pin) = self.pins.get_mut(&id) {
            pin.clone_from(value);
        }
    }

    pub fn compare(&mut self, sim: &Simulator<'_>, sample: Sample) -> Result<()> {
        let design = sim.design();
        let top = &design.instances[0].source;
        let inputs = design
            .top_ports()
            .iter()
            .filter(|p| p.direction != HwDirection::Out)
            .map(|p| {
                let value = self
                    .pins
                    .get(&p.signal)
                    .unwrap_or_else(|| sim.read(p.signal));
                (p.name.clone(), value.clone())
            })
            .collect();
        let context = || {
            format!(
                "step {}, {} (cycle {}, sample {})",
                sample.step, sample.phase, sample.cycle, sample.time
            )
        };
        let expected = self
            .model
            .0
            .borrow_mut()
            .eval(&inputs, Some(&sample))
            .map_err(|e| {
                located(
                    top.span(),
                    format!("{}: {} reference {e}", context(), top.path),
                )
            })?;
        for port in design
            .top_ports()
            .iter()
            .filter(|p| p.direction != HwDirection::In)
        {
            let observed = sim.read(port.signal);
            let expected = &expected[&port.name];
            if observed != expected {
                return Err(located(
                    design.signal(port.signal).source.span(),
                    format!(
                        "{}: reference mismatch at {}.{}: expected {expected}, observed {observed}",
                        context(),
                        top.path,
                        port.name
                    ),
                ));
            }
        }
        Ok(())
    }
}
