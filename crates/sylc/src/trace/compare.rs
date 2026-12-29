//! Pair resolved Syl paths, then adapt a streaming comparison to the CLI schema.
use super::{
    Edge, Input, Result, TraceArgs,
    budget::Limit,
    error,
    report::{ComparedSignal, Comparison, Coverage, Mismatch, Report, Sample, Signal},
};
use syl_sim::vcd::compare::{self, Alignment, Error, Options, Unit};

pub(super) fn run(left: Input, right: Input, options: &TraceArgs) -> Result<Report> {
    let mut signals = Vec::with_capacity(left.bindings.len());
    for (path, binding) in &left.bindings {
        let other = right.bindings.get(path).ok_or_else(|| {
            error(format!(
                "second recording lacks {path}, select paths with --signal"
            ))
        })?;
        signals.push(compare::Signal {
            path,
            left: &binding.raw,
            right: &other.raw,
        });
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

    let alignment = match (left.clock.as_deref(), right.clock.as_deref()) {
        (Some(a), Some(b)) => match options.edge.unwrap_or_default() {
            Edge::Rising => Alignment::Rising(a, b),
            Edge::Falling => Alignment::Falling(a, b),
        },
        _ if options.by_tick => Alignment::Tick,
        _ => Alignment::Time,
    };
    let mut config = Options::new(alignment, &signals);
    config.context = options.context.unwrap_or(config.context);
    config.max_value_bytes = options.max_value_bytes;
    let result = left
        .reader
        .compare(right.reader, &config)
        .map_err(|err| match err {
            Error::Left(reason) => left.source.error(reason),
            Error::Right(reason) => right.source.error(reason),
            Error::MissingTimescale => error(format!("{err}, use --by-tick or --clock")),
            Error::DifferentStarts => error(format!("{err}, use --clock to align edges")),
            Error::SignalLimit(limit) => Limit::Signals.error(limit),
            Error::ComparisonLimit(limit) => Limit::Comparison.error(limit),
            Error::Incomplete(coverage) => error(warning(coverage)),
            _ => error(err.to_string()),
        })?;
    let signals = result
        .signals()
        .map(|(path, a, b)| {
            let mut signal = Signal::new(path, &left.bindings[path], Some(a));
            let other = &right.bindings[path];
            signal.compared = Some(ComparedSignal {
                vcd_path: other.raw.clone(),
                code: other.signal.code.clone(),
                value: b.to_binary(),
            });
            signal
        })
        .collect();
    let mut report = Report::new(
        left.source.recording(result.left_range),
        result.left_tick,
        signals,
    );
    let c = result.coverage;
    let edges = matches!(c.unit, Unit::RisingEdge | Unit::FallingEdge);
    report.comparison = Some(Comparison {
        vcd: right.source.recording(result.right_range),
        at: result.right_tick.to_string(),
        alignment: c.unit.to_string(),
        clock: options.clock.clone(),
        samples: c.samples.to_string(),
        coverage: Coverage {
            complete: c.complete(),
            left_edges: edges.then(|| c.left.to_string()),
            right_edges: edges.then(|| c.right.to_string()),
            warning: (!c.complete()).then(|| warning(c)),
        },
        equal: result.mismatch.is_none(),
    });
    report.mismatch = result.mismatch.map(|diff| Mismatch {
        path: diff.path,
        alignment: c.unit.to_string(),
        sample: sample(diff.sample),
        context: diff.context.into_iter().map(sample).collect(),
    });
    Ok(report)
}

fn sample(data: compare::Sample) -> Sample {
    Sample {
        time: data.time.to_string(),
        left_tick: data.left_tick.to_string(),
        right_tick: data.right_tick.to_string(),
        left: data.left.to_binary(),
        right: data.right.to_binary(),
    }
}

fn warning(c: compare::Coverage) -> String {
    match c.unit {
        Unit::RisingEdge | Unit::FallingEdge => format!(
            "unequal clock edge counts, left {}, right {}, compared {} paired edges",
            c.left, c.right, c.samples,
        ),
        Unit::Tick | Unit::Femtosecond => format!(
            "recordings end at different times, left {}, right {} ({}), compared {} samples. Use --clock to align edges",
            c.left, c.right, c.unit, c.samples,
        ),
    }
}
