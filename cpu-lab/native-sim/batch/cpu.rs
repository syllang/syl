use std::{sync::Mutex, time::Instant};

use syl_sim::{BatchCpuSimulator, FastBatchCpuSimulator, FastProgram, SimDesign, Simulator, StateMode};

use crate::{Metrics, Ports, Result, Trace, ns};

pub enum Cpu<'d> {
    Scalar(Vec<Simulator<'d>>),
    Batch(BatchCpuSimulator<'d>),
    Fast(FastBatchCpuSimulator, &'d FastProgram),
}

impl<'d> Cpu<'d> {
    pub fn new(
        design: &'d SimDesign,
        batch: usize,
        engine: &str,
        fast: &'d FastProgram,
    ) -> Self {
        match engine {
            "scalar" => Self::Scalar(
                (0..batch).map(|_| Simulator::with_mode(design, StateMode::TwoState)).collect(),
            ),
            "batch_cpu" => Self::Batch(BatchCpuSimulator::new(design, batch)),
            "fast_batch_cpu" => Self::Fast(FastBatchCpuSimulator::new(fast, batch, 64), fast),
            _ => unreachable!(),
        }
    }

    pub fn run(
        &mut self,
        ports: &Ports,
        samples: &crate::Stimulus,
        detail: bool,
    ) -> Result<(Trace, Metrics)> {
        let start = Instant::now();
        let trace = Mutex::new(Trace::new(samples.batch, if detail { samples.cycles } else { 1 }, start));
        let mut metrics = Metrics::default();
        match self {
            Self::Scalar(sims) => {
                let mut trace = trace.lock().unwrap();
                for cycle in 0..samples.cycles {
                    let input = samples.row(cycle);
                    let timer = Instant::now();
                    for (lane, sim) in sims.iter_mut().enumerate() {
                        sim.drive(ports.reset, input.reset.clone())?;
                        sim.drive(ports.data, input.values[lane].clone())?;
                    }
                    metrics.input_ns += ns(timer);
                    let timer = Instant::now();
                    for sim in sims.iter_mut() {
                        sim.tick("clk")?;
                    }
                    metrics.step_ns += ns(timer);
                    if detail || cycle + 1 == samples.cycles {
                        let timer = Instant::now();
                        for (lane, sim) in sims.iter().enumerate() {
                            let words = ports.outputs.map(|id| sim.read(id).as_u64());
                            trace.put(detail, cycle, lane, crate::known(words)?, ns(start));
                        }
                        metrics.output_ns += ns(timer);
                    }
                }
            }
            Self::Batch(sim) => {
                let mut trace = trace.lock().unwrap();
                for cycle in 0..samples.cycles {
                    let input = samples.row(cycle);
                    let timer = Instant::now();
                    sim.broadcast(ports.reset, input.reset.clone())?;
                    sim.drive_batch(ports.data, input.values)?;
                    metrics.input_ns += ns(timer);
                    let timer = Instant::now();
                    sim.tick("clk")?;
                    metrics.step_ns += ns(timer);
                    if detail || cycle + 1 == samples.cycles {
                        let timer = Instant::now();
                        for lane in 0..samples.batch {
                            let words = ports.outputs.map(|id| sim.read(lane, id).and_then(|v| v.as_u64()));
                            trace.put(detail, cycle, lane, crate::known(words)?, ns(start));
                        }
                        metrics.output_ns += ns(timer);
                    }
                }
            }
            Self::Fast(sim, program) => {
                let stats = Mutex::new(Ok::<_, String>(Metrics::default()));
                sim.for_each_tile(1, |first, tile| {
                    let mut trace = trace.lock().unwrap();
                    let mut stats = stats.lock().unwrap();
                    let Ok(metrics) = &mut *stats else { return };
                    for cycle in 0..samples.cycles {
                        let input = samples.row(cycle);
                        let timer = Instant::now();
                        tile.input_word(program, ports.reset, 0).fill(u64::from(cycle == 0));
                        let dst = tile.input_word(program, ports.data, 0);
                        let end = first + dst.len();
                        dst.copy_from_slice(&input.words[first..end]);
                        metrics.input_ns += ns(timer);
                        let timer = Instant::now();
                        if let Err((lane, edge)) = tile.tick(program) {
                            *stats = Err(format!("unexpected FastBatch assertion at lane {}, edge {edge}", first + lane));
                            return;
                        }
                        metrics.step_ns += ns(timer);
                        if detail || cycle + 1 == samples.cycles {
                            let timer = Instant::now();
                            let [data, marker] = ports.outputs.map(|id| tile.word(program, id, 0));
                            for lane in 0..tile.lanes() {
                                trace.put(detail, cycle, first + lane, [data[lane], marker[lane]], ns(start));
                            }
                            metrics.output_ns += ns(timer);
                        }
                    }
                });
                metrics = stats.into_inner().unwrap()?;
            }
        }
        metrics.wall_ns = ns(start);
        Ok((trace.into_inner().unwrap(), metrics))
    }
}
