//! Independent native test traces. Only clocks and resets have implicit drivers.
use crate::{Report, cli::TestOptions, cli_error, output::write_stdout_line};
use serde::Serialize;
use std::time::Instant;
use syl_sim::{
    ClockEvent, HwDirection, HwResetPolarity, RuntimeError, SimDesign, SimError, Simulator, Value,
};
use syl_span::Diagnostic;

pub(crate) const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum Status {
    Pass,
    Fail,
    NoTests,
}

#[derive(Serialize)]
struct Case<'a> {
    name: &'a str,
    status: &'static str,
    cycles: u64,
    elapsed_us: u128,
    failure_cycle: Option<u64>,
    message: Option<String>,
    logs: Vec<String>,
}

pub(super) fn run<'a>(
    opts: &TestOptions,
    machine: bool,
    report: &mut Report,
    names: impl Iterator<Item = &'a str>,
    build: impl Fn(&str) -> Result<SimDesign, SimError>,
) -> Result<(), Box<Diagnostic>> {
    let mut cases = Vec::new();
    let total = opts
        .cycles
        .checked_add(opts.reset_cycles)
        .ok_or_else(|| cli_error("E_TEST", "cycle count overflow"))?;
    for name in names.filter(|name| {
        (name.starts_with("Test") || name.starts_with("test_"))
            && opts
                .filter
                .as_ref()
                .is_none_or(|pattern| name.contains(pattern))
    }) {
        let start = Instant::now();
        let mut case = Case {
            name,
            status: "PASS",
            cycles: 0,
            elapsed_us: 0,
            failure_cycle: None,
            message: None,
            logs: Vec::new(),
        };
        let result = build(name).map_err(|e| e.to_string()).and_then(|design| {
            simulate(&design, total, opts.reset_cycles, &mut case).map_err(|e| {
                if let RuntimeError::Assertion(f) = &e {
                    case.failure_cycle = Some(f.cycle);
                    case.cycles = f.cycle;
                }
                e.to_string()
            })
        });
        case.elapsed_us = start.elapsed().as_micros();
        if let Err(message) = result {
            case.status = "FAIL";
            case.message = Some(message);
        }
        cases.push(case);
    }
    let failed = cases.iter().filter(|case| case.message.is_some()).count();
    let passed = cases.len() - failed;
    let status = match (passed, failed) {
        (0, 0) => Status::NoTests,
        (_, 0) => Status::Pass,
        _ => Status::Fail,
    };
    if opts.json {
        let mut summary = serde_json::json!({
            "tests": cases, "passed": passed, "failed": failed, "reset_cycles": opts.reset_cycles
        });
        if machine {
            summary["schema_version"] = SCHEMA_VERSION.into();
            summary["status"] = serde_json::json!(status);
        }
        write_stdout_line(summary)?;
    } else {
        for case in &cases {
            for log in &case.logs {
                write_stdout_line(log)?;
            }
            write_stdout_line(format_args!(
                "{} {} cycles={} ({} us) {}",
                case.status,
                case.name,
                case.cycles,
                case.elapsed_us,
                case.message.as_deref().unwrap_or_default()
            ))?;
        }
        write_stdout_line(format_args!("{passed} passed, {failed} failed"))?;
    }
    // A setup or output error has no completed test report. Record a verdict
    // only once the selected stdout format has been written successfully.
    report.test_status = Some(status);
    match status {
        Status::Pass => Ok(()),
        Status::NoTests => Err(cli_error("E_TEST", "no matching Test* or test_* cells")),
        Status::Fail => Err(cli_error(
            "E_TEST",
            format!("{failed} hardware tests failed"),
        )),
    }
}

fn simulate(
    design: &SimDesign,
    total: u64,
    reset_cycles: u64,
    case: &mut Case<'_>,
) -> Result<(), RuntimeError> {
    let mut sim = Simulator::new(design);
    sim.set_log_sink(|line| case.logs.push(line.to_owned()));
    let mut clock = None;
    let mut resets = Vec::new();
    for port in design
        .top_ports()
        .iter()
        .filter(|p| p.direction != HwDirection::Out)
    {
        if let Ok(id) = sim.clock(&port.name) {
            if clock.replace(id).is_some() {
                return Err(RuntimeError::Invalid("test requires a single clock".into()));
            }
            sim.drive(port.signal, Value::zero(1))?;
        } else if let Some(reset) = design.resets.iter().find(|r| r.signal == port.signal) {
            resets.push(reset);
        } else {
            return Err(RuntimeError::Invalid(format!(
                "undriven test input {}",
                port.name
            )));
        }
    }
    let id = clock.ok_or_else(|| RuntimeError::Invalid("test requires a clock input".into()))?;
    for i in 0..total {
        for reset in &resets {
            let high = (i < reset_cycles) == (reset.polarity == HwResetPolarity::ActiveHigh);
            sim.drive(reset.signal, Value::from_u64(1, high.into()))?;
        }
        sim.step_clocks(&[ClockEvent::Rising(id)])?;
        sim.step_clocks(&[ClockEvent::Falling(id)])?;
        case.cycles = sim.cycle();
    }
    Ok(())
}
