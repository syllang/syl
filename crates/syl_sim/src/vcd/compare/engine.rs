use super::{
    Alignment, Budget, Comparison, Coverage, Error, Mismatch, Options, Sample, Unit, VcdReader,
    stream::{Side, pairs},
};
use crate::Value;
use std::{collections::VecDeque, io::BufRead};

type Result<T> = std::result::Result<T, Error>;

pub(super) fn run(
    left: VcdReader<impl BufRead>,
    right: VcdReader<impl BufRead>,
    options: &Options<'_>,
) -> Result<Comparison> {
    let radius = usize::from(options.context);
    if radius > 64 {
        return Err(Error::Invalid("context must be in 0..=64".into()));
    }
    let mut budget = Budget {
        limit: options.max_value_bytes,
        remaining: options.max_value_bytes,
    };
    let pairs = pairs(left.signals(), right.signals(), options, &mut budget)?;
    let (clock_a, clock_b) = match options.alignment {
        Alignment::Rising(a, b) | Alignment::Falling(a, b) => (Some(a), Some(b)),
        _ => (None, None),
    };
    let scales = (left.timescale_fs(), right.timescale_fs());
    let mut left = Side::new(left, pairs.iter().map(|p| p.left), clock_a, Error::Left)?;
    let mut right = Side::new(right, pairs.iter().map(|p| p.right), clock_b, Error::Right)?;
    let timeline = Timeline::new(options.alignment, scales, left.start, right.start)?;

    let mut stamps = VecDeque::<Stamp>::new();
    let mut mismatch = None::<(usize, Mismatch)>;
    let mut count = 0;
    let coverage = loop {
        let time = match timeline.advance(&mut left, &mut right, count)? {
            Step::Sample(time) => time,
            Step::End(coverage) => break coverage,
        };
        count += 1;
        let stamp = Stamp {
            count,
            time,
            left: left.end,
            right: right.end,
        };
        if let Some((index, diff)) = &mut mismatch {
            if count - stamps.back().unwrap().count <= radius as u128 {
                let pair = &pairs[*index];
                diff.context.push(stamp.sample(
                    left.current(pair.left),
                    right.current(pair.right),
                    &mut budget,
                )?);
            }
            continue;
        }
        if count == 1 {
            for pair in &pairs {
                left.require_initial(pair.left, &pair.path)?;
            }
            for pair in &pairs {
                right.require_initial(pair.right, &pair.path)?;
            }
        }
        // All paths change on the first sample. A new mismatch can then only
        // arise on a changed identifier. Indices follow logical path order.
        let first = left
            .changed_pairs()
            .chain(right.changed_pairs())
            .filter(|&i| left.current(pairs[i].left) != right.current(pairs[i].right))
            .min();
        left.remember(count, radius + 1, &mut budget)?;
        right.remember(count, radius + 1, &mut budget)?;
        stamps.push_back(stamp);
        if stamps.len() > radius + 1 {
            stamps.pop_front();
        }
        if let Some(index) = first {
            let pair = &pairs[index];
            let context = stamps
                .iter()
                .map(|stamp| {
                    stamp.sample(
                        left.at(pair.left, stamp.count),
                        right.at(pair.right, stamp.count),
                        &mut budget,
                    )
                })
                .collect::<Result<_>>()?;
            mismatch = Some((
                index,
                Mismatch {
                    path: pair.path.clone(),
                    sample: stamp.sample(
                        left.current(pair.left),
                        right.current(pair.right),
                        &mut budget,
                    )?,
                    context,
                },
            ));
        }
    };
    if mismatch.is_none() && !coverage.complete() {
        return Err(Error::Incomplete(coverage));
    }
    let at = stamps
        .back()
        .ok_or_else(|| Error::Invalid(format!("no comparable {} samples", coverage.unit)))?;
    // Histories stop at the mismatch or last aligned edge. Tails are fully
    // validated without advancing the values returned for that phase.
    Ok(Comparison {
        coverage,
        left_range: (left.start, left.end),
        right_range: (right.start, right.end),
        left_tick: at.left,
        right_tick: at.right,
        mismatch: mismatch.map(|(_, diff)| diff),
        pairs,
        left: left.into_values(),
        right: right.into_values(),
    })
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
            time: self.time,
            left_tick: self.left,
            right_tick: self.right,
            left: left.clone(),
            right: right.clone(),
        })
    }
}

enum Step {
    Sample(u128),
    End(Coverage),
}

enum Timeline {
    Time { left: u64, right: u64 },
    Edge { rising: bool },
}

impl Timeline {
    fn new(
        alignment: Alignment<'_>,
        (a, b): (Option<u64>, Option<u64>),
        start_left: u64,
        start_right: u64,
    ) -> Result<Self> {
        let (left, right) = match alignment {
            Alignment::Rising(..) => return Ok(Self::Edge { rising: true }),
            Alignment::Falling(..) => return Ok(Self::Edge { rising: false }),
            Alignment::Tick => (1, 1),
            Alignment::Time if a == b => (1, 1),
            Alignment::Time => a.zip(b).ok_or(Error::MissingTimescale)?,
        };
        if scaled(start_left, left) != scaled(start_right, right) {
            return Err(Error::DifferentStarts);
        }
        Ok(Self::Time { left, right })
    }

    fn advance(
        &self,
        a: &mut Side<impl BufRead>,
        b: &mut Side<impl BufRead>,
        samples: u128,
    ) -> Result<Step> {
        match *self {
            Self::Edge { rising } => {
                let (first, second) = (a.next_edge(rising)?, b.next_edge(rising)?);
                if first && second {
                    return Ok(Step::Sample(samples + 1));
                }
                Ok(Step::End(Coverage {
                    unit: if rising {
                        Unit::RisingEdge
                    } else {
                        Unit::FallingEdge
                    },
                    samples,
                    left: samples + a.tail_edges(rising, first)?,
                    right: samples + b.tail_edges(rising, second)?,
                }))
            }
            Self::Time { left, right } => {
                if let (Some(x), Some(y)) = (a.peek(), b.peek()) {
                    let (x, y) = (scaled(x, left), scaled(y, right));
                    if x <= y {
                        a.advance()?;
                    }
                    if y <= x {
                        b.advance()?;
                    }
                    return Ok(Step::Sample(x.min(y)));
                }
                a.finish_time()?;
                b.finish_time()?;
                Ok(Step::End(Coverage {
                    unit: if left == 1 && right == 1 {
                        Unit::Tick
                    } else {
                        Unit::Femtosecond
                    },
                    samples,
                    left: scaled(a.end, left),
                    right: scaled(b.end, right),
                }))
            }
        }
    }
}

// The largest supported scale is 100 seconds. Its product with a u64 VCD
// tick fits in u128, including times beyond JavaScript's safe integer range.
fn scaled(tick: u64, factor: u64) -> u128 {
    u128::from(tick) * u128::from(factor)
}
