//! Merge physical timelines or settled clock edges, retaining a bounded window
//! of selected changes. A difference never short-circuits validation of a dump.
use super::{
    Budget, Edge, Input, Result, TraceArgs, error,
    report::{ComparedSignal, Comparison, Coverage, Mismatch, Report, Sample, Signal},
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use syl_sim::{Value, vcd::VcdId};

pub(super) fn run(
    left: Input,
    right: Input,
    options: &TraceArgs,
    budget: &mut Budget,
) -> Result<Report> {
    validate_paths(&left, &right)?;
    let alignment = Alignment::new(&left, &right, options)?;
    let mut left = Side::new(left);
    let mut right = Side::new(right);
    let radius = usize::from(options.context.unwrap_or(2));
    let mut stamps = VecDeque::<Stamp>::new();
    let mut mismatch = None::<Mismatch>;
    let mut count = 0;
    let coverage = loop {
        let time = match alignment.advance(&mut left, &mut right, count)? {
            Step::Sample(time) => time,
            Step::End(coverage) => break coverage,
        };
        count += 1;
        let stamp = Stamp {
            count,
            time,
            left: left.input.end,
            right: right.input.end,
        };
        if let Some(diff) = &mut mismatch {
            if count - stamps.back().unwrap().count <= radius as u128 {
                diff.context.push(stamp.sample(
                    left.current(&diff.path),
                    right.current(&diff.path),
                    budget,
                )?);
            }
            continue;
        }
        if count == 1 {
            left.require_initial_values()?;
            right.require_initial_values()?;
        }
        // All paths are checked on the first sample. On subsequent samples a
        // new difference must be caused by at least one changed identifier.
        let path = left
            .changed_paths()
            .chain(right.changed_paths())
            .filter(|path| left.current(path) != right.current(path))
            .min()
            .map(str::to_owned);
        left.remember(count, radius + 1, budget)?;
        right.remember(count, radius + 1, budget)?;
        stamps.push_back(stamp);
        if stamps.len() > radius + 1 {
            stamps.pop_front();
        }
        if let Some(path) = path {
            let context = stamps
                .iter()
                .map(|stamp| {
                    stamp.sample(
                        left.at(&path, stamp.count),
                        right.at(&path, stamp.count),
                        budget,
                    )
                })
                .collect::<Result<_>>()?;
            mismatch = Some(Mismatch {
                alignment: alignment.label(),
                sample: stamp.sample(left.current(&path), right.current(&path), budget)?,
                path,
                context,
            });
        }
    };
    // A shorter recording can establish a difference, never equality. Preserve
    // a concrete mismatch from the paired samples after validating both tails.
    if mismatch.is_none()
        && let Some(warning) = &coverage.warning
    {
        return Err(error(warning));
    }
    let at = stamps
        .back()
        .ok_or_else(|| error(format!("no comparable {} samples", alignment.label())))?;
    // The last aligned edge may precede the final VCD changes. Use the saved
    // values at the requested phase, even after reading both files through EOF.
    let signals = left
        .input
        .bindings
        .iter()
        .map(|(path, binding)| {
            let mut signal = Signal::new(path, binding, Some(left.at(path, at.count)));
            let other = &right.input.bindings[path];
            signal.compared = Some(ComparedSignal {
                vcd_path: other.raw.clone(),
                code: other.signal.code.clone(),
                value: right.at(path, at.count).to_binary(),
            });
            signal
        })
        .collect();
    let mut report = Report::new(left.input.metadata(), at.left, signals);
    report.comparison = Some(Comparison {
        vcd: right.input.metadata(),
        at: at.right.to_string(),
        alignment: alignment.label(),
        clock: options.clock.clone(),
        samples: count.to_string(),
        coverage,
        equal: mismatch.is_none(),
    });
    report.mismatch = mismatch;
    Ok(report)
}

fn validate_paths(left: &Input, right: &Input) -> Result<()> {
    for (path, binding) in &left.bindings {
        let other = right.bindings.get(path).ok_or_else(|| {
            error(format!(
                "second recording lacks {path}, select paths with --signal"
            ))
        })?;
        let (a, b) = (&binding.signal, &other.signal);
        if a.width != b.width {
            return Err(error(format!(
                "{path} has different widths ({} and {})",
                a.width, b.width
            )));
        }
        if let (Some(range), Some(other)) = (a.range, b.range)
            && range != other
        {
            return Err(error(format!("{path} has different packed ranges")));
        }
    }
    if let Some(path) = right
        .bindings
        .keys()
        .find(|p| !left.bindings.contains_key(*p))
    {
        return Err(error(format!(
            "first recording lacks {path}, select paths with --signal"
        )));
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Stamp {
    count: u128,
    time: u128,
    left: u64,
    right: u64,
}

impl Stamp {
    fn sample(&self, left: &Value, right: &Value, budget: &mut Budget) -> Result<Sample> {
        budget.comparison(u64::from(left.width()) + u64::from(right.width()))?;
        Ok(Sample {
            time: self.time.to_string(),
            left_tick: self.left.to_string(),
            right_tick: self.right.to_string(),
            left: left.to_binary(),
            right: right.to_binary(),
        })
    }
}

enum Step {
    Sample(u128),
    End(Coverage),
}

enum Alignment {
    Time { left: u64, right: u64 },
    Edge(Edge),
}

impl Alignment {
    fn new(left: &Input, right: &Input, options: &TraceArgs) -> Result<Self> {
        if options.clock.is_some() {
            return Ok(Self::Edge(options.edge.unwrap_or_default()));
        }
        let (a, b) = if options.by_tick || left.timescale_fs == right.timescale_fs {
            (1, 1)
        } else {
            left.timescale_fs
                .zip(right.timescale_fs)
                .ok_or_else(|| error("one recording lacks $timescale, use --by-tick or --clock"))?
        };
        if scaled(left.start, a) != scaled(right.start, b) {
            return Err(error(
                "recordings start at different times, use --clock to align edges",
            ));
        }
        Ok(Self::Time { left: a, right: b })
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Time { left: 1, right: 1 } => "tick",
            Self::Time { .. } => "fs",
            Self::Edge(Edge::Rising) => "rising_edge",
            Self::Edge(Edge::Falling) => "falling_edge",
        }
    }

    fn advance(&self, a: &mut Side, b: &mut Side, count: u128) -> Result<Step> {
        match *self {
            Self::Edge(edge) => {
                let (first, second) = (a.next_edge(edge)?, b.next_edge(edge)?);
                if first && second {
                    return Ok(Step::Sample(count + 1));
                }
                let left = count + a.tail_edges(edge, first)?;
                let right = count + b.tail_edges(edge, second)?;
                Ok(Step::End(Coverage {
                    complete: left == right,
                    left_edges: Some(left.to_string()),
                    right_edges: Some(right.to_string()),
                    warning: (left != right).then(|| format!(
                        "unequal clock edge counts, left {left}, right {right}, compared {count} paired edges"
                    )),
                }))
            }
            Self::Time { left, right } => {
                if let (Some(x), Some(y)) = (a.input.peek(), b.input.peek()) {
                    let (x, y) = (scaled(x, left), scaled(y, right));
                    if x <= y {
                        a.advance()?;
                    }
                    if y <= x {
                        b.advance()?;
                    }
                    return Ok(Step::Sample(x.min(y)));
                }
                while a.input.next()?.is_some() {}
                while b.input.next()?.is_some() {}
                let x = scaled(a.input.end, left);
                let y = scaled(b.input.end, right);
                Ok(Step::End(Coverage {
                    complete: x == y,
                    left_edges: None,
                    right_edges: None,
                    warning: (x != y).then(|| format!(
                        "recordings end at different times, left {x}, right {y} ({}), compared {count} samples. Use --clock to align edges",
                        self.label()
                    )),
                }))
            }
        }
    }
}

// Largest supported scale is 100 seconds. Its product with a u64 VCD tick
// fits in u128, including files with timestamps outside JavaScript's safe range.
fn scaled(tick: u64, factor: u64) -> u128 {
    u128::from(tick) * u128::from(factor)
}

struct Side {
    input: Input,
    names: BTreeMap<VcdId, Vec<String>>,
    values: BTreeMap<VcdId, Value>,
    changed: BTreeSet<VcdId>,
    recent: BTreeMap<VcdId, VecDeque<(u128, Value)>>,
}

impl Side {
    fn new(input: Input) -> Self {
        let mut names = BTreeMap::new();
        for (path, binding) in &input.bindings {
            names
                .entry(binding.signal.id)
                .or_insert_with(Vec::new)
                .push(path.clone());
        }
        Self {
            input,
            names,
            values: BTreeMap::new(),
            changed: BTreeSet::new(),
            recent: BTreeMap::new(),
        }
    }

    fn advance(&mut self) -> Result<()> {
        let tick = self.input.next()?.expect("peeked timestamp");
        for (id, value) in tick.updates {
            if self.values.get(&id) != Some(&value) {
                self.changed.insert(id);
                self.values.insert(id, value);
            }
        }
        Ok(())
    }

    fn next_edge(&mut self, edge: Edge) -> Result<bool> {
        let clock = self.input.clock.expect("validated clock");
        let desired = u64::from(edge == Edge::Rising);
        while self.input.peek().is_some() {
            let previous = self.values.get(&clock).and_then(Value::as_u64);
            self.advance()?;
            let Some(value) = self.values.get(&clock) else {
                continue;
            };
            let level = value.as_u64().ok_or_else(|| {
                error(format!(
                    "{}: clock is {value} at tick {}",
                    self.input.metadata().file,
                    self.input.end
                ))
            })?;
            if previous == Some(1 - desired) && level == desired {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn tail_edges(&mut self, edge: Edge, found: bool) -> Result<u128> {
        let mut count = u128::from(found);
        while self.next_edge(edge)? {
            count += 1;
        }
        Ok(count)
    }

    fn require_initial_values(&self) -> Result<()> {
        for (path, binding) in &self.input.bindings {
            if !self.values.contains_key(&binding.signal.id) {
                return Err(error(format!(
                    "{}: no recorded value for {path} at the first sample",
                    self.input.metadata().file
                )));
            }
        }
        Ok(())
    }

    fn changed_paths(&self) -> impl Iterator<Item = &str> {
        self.changed
            .iter()
            .filter_map(|id| self.names.get(id))
            .flatten()
            .map(String::as_str)
    }

    fn current(&self, path: &str) -> &Value {
        &self.values[&self.input.bindings[path].signal.id]
    }

    // At most one entry per code and sample, including all intermediate
    // activity between edges. N entries cover the last N sample positions.
    fn remember(&mut self, sample: u128, limit: usize, budget: &mut Budget) -> Result<()> {
        for id in std::mem::take(&mut self.changed) {
            let changes = self.recent.entry(id).or_default();
            if changes.len() == limit {
                changes.pop_front();
            } else {
                budget.history(self.values[&id].width())?;
            }
            changes.push_back((sample, self.values[&id].clone()));
        }
        Ok(())
    }

    fn at(&self, path: &str, sample: u128) -> &Value {
        self.recent[&self.input.bindings[path].signal.id]
            .iter()
            .rev()
            .find(|(time, _)| *time <= sample)
            .map(|(_, value)| value)
            .expect("sample in retained history")
    }
}
