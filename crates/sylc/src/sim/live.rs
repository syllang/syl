//! One interactive session owns one reference trajectory. Each input record
//! gets exactly one flushed JSON response, even for a recoverable rejection.
mod catalog;
mod messages;
mod request;

use super::{MAX_INTERACTIVE_BYTES, Result, error, located, runtime};
use crate::cli::SimArgs;
use messages::{Logs, Warnings};
use request::{Action, Observations, Step};
use serde_json::{Value as Json, json};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    io::{self, BufRead, Read, Write},
};
use syl_session::AnalysisSnapshot;
use syl_sim::{
    DomainId, HwDirection, HwResetPolarity, MemId, RuntimeError, SimDesign, SimPort, Simulator,
    Value, live::validate_test_design,
};
use syl_span::Diagnostic;

struct Session<'d> {
    sim: Simulator<'d>,
    catalog: catalog::Catalog<'d>,
    ports: BTreeMap<&'d str, &'d SimPort>,
    clocks: BTreeMap<&'d str, DomainId>,
    step: u64,
    fail_on_x: bool,
}

impl<'d> Session<'d> {
    fn new(design: &'d SimDesign, snapshot: &'d AnalysisSnapshot, args: &SimArgs) -> Result<Self> {
        validate_test_design(design).map_err(error)?;
        let mut sim = Simulator::new(design);
        sim.strict_unique = args.strict_unique;
        sim.fail_on_unknown_assertion = args.fail_on_x;
        let mut ports = BTreeMap::new();
        let mut clocks = BTreeMap::new();
        for port in design.top_ports() {
            let name = port.name.as_str();
            if ports.insert(name, port).is_some() {
                return Err(error(format!("duplicate port {name}")));
            }
            if port.direction != HwDirection::Out
                && let Ok(id) = sim.clock(name)
            {
                sim.drive(port.signal, Value::zero(1)).map_err(runtime)?;
                clocks.insert(name, id);
            }
        }
        Ok(Self {
            sim,
            catalog: catalog::Catalog::new(design, snapshot),
            ports,
            clocks,
            step: 0,
            fail_on_x: args.fail_on_x,
        })
    }

    fn ready(&self, snapshot: &AnalysisSnapshot) -> Result<Json> {
        let design = self.sim.design();
        let mut ports = Vec::new();
        for port in design.top_ports() {
            let direction = match port.direction {
                HwDirection::In => "in",
                HwDirection::Out => "out",
                HwDirection::InOut => "inout",
                _ => return Err(error(format!("unsupported direction for {}", port.name))),
            };
            let reset = design
                .resets
                .iter()
                .find(|reset| reset.signal == port.signal && port.direction != HwDirection::Out)
                .map(|reset| {
                    if reset.polarity == HwResetPolarity::ActiveHigh {
                        "high"
                    } else {
                        "low"
                    }
                });
            ports.push(json!({
                "name":port.name, "direction":direction, "width":design.signal(port.signal).width,
                "clock":self.clocks.contains_key(port.name.as_str()), "reset":reset,
            }));
        }
        Ok(json!({
            "schema_version":1, "event":"ready", "ports":ports,
            "top":design.instances[0].source.path,
            "source_sha256":crate::trace::source_digest(snapshot, design).map_err(error)?,
            "memory_sha256":crate::case::live_memory_digest(design),
            "strict_unique":self.sim.strict_unique, "fail_on_x":self.fail_on_x,
        }))
    }

    fn observe_values(&self, read: &Observations) -> Json {
        let values: BTreeMap<_, _> = read
            .iter()
            .map(|(name, id)| (name, self.sim.read(*id).to_binary()))
            .collect();
        json!({"ok":true, "step":self.step, "cycle":self.sim.cycle(), "values":values})
    }

    fn observe_memory(&self, id: MemId, range: std::ops::Range<u32>) -> Json {
        let design = self.sim.design();
        let memory = &design.memories[id.0];
        let top = &design.instances[0];
        // Family.module uses the same canonical Syl name as Instance::top.
        // Retain the actual instance chain, independent of the requested alias.
        let Some(relative) = memory
            .source
            .path
            .strip_prefix(&top.source.path)
            .and_then(|s| s.strip_prefix('.'))
        else {
            return self.rejected("memory path is outside the selected top".into());
        };
        let root = design.families[top.template.0].module.join(".");
        let address = range.start;
        let words: Option<Vec<_>> = range
            .map(|i| self.sim.memory(id, i).map(Value::to_binary))
            .collect();
        let Some(words) = words else {
            return self.rejected("memory window unavailable".into());
        };
        json!({
            "ok":true, "step":self.step, "cycle":self.sim.cycle(),
            "path":memory.source.path, "canonical_path":format!("{root}.{relative}"),
            "width":memory.width, "depth":memory.depth,
            "address":address, "words":words,
        })
    }

    fn rejected(&self, message: String) -> Json {
        json!({
            "ok":false, "terminal":false, "step":self.step, "cycle":self.sim.cycle(),
            "error":{"code":"invalid","message":message,"phase":"validate"}
        })
    }

    fn pulse(&mut self, step: &Step) -> std::result::Result<(), Failure> {
        for (id, value) in &step.drive {
            self.sim
                .drive(*id, value.clone())
                .map_err(|e| Failure::runtime(e, "drive"))?;
        }
        self.sim
            .eval_comb()
            .map_err(|e| Failure::runtime(e, "drive"))?;
        if !step.rising.is_empty() {
            self.sim
                .step_clocks(&step.rising)
                .map_err(|e| Failure::runtime(e, "rising"))?;
            self.sim
                .step_clocks(&step.falling)
                .map_err(|e| Failure::runtime(e, "falling"))?;
        }
        Ok(())
    }

    fn advance(
        &mut self,
        step: Step,
        warnings: &mut Warnings,
    ) -> std::result::Result<Json, Failure> {
        for iteration in 1..=step.repeat {
            self.step += 1;
            let sample = self.pulse(&step);
            warnings.capture(&self.catalog, self.sim.unique_violations.drain(..));
            sample?;
            if iteration == step.repeat {
                self.check_expectations(&step)?;
            }
            if self.fail_on_x
                && let Some(port) =
                    self.sim.design().top_ports().iter().find(|p| {
                        p.direction != HwDirection::In && !self.sim.read(p.signal).is_known()
                    })
            {
                let net = self.sim.design().signal(port.signal);
                let actual = self.sim.read(port.signal);
                return Err(Failure {
                    diagnostic: located(
                        net.source.span(),
                        format!("unknown output {}={actual}", port.name),
                    ),
                    detail: json!({"code":"runtime", "phase":"expect", "path":port.name, "actual":actual.to_binary()}),
                });
            }
        }
        Ok(self.observe_values(&step.read))
    }

    fn check_expectations(&self, step: &Step) -> std::result::Result<(), Failure> {
        for (path, id, expected) in &step.expect {
            let actual = self.sim.read(*id);
            if actual != expected {
                let message = format!("{path}: expected {expected}, observed {actual}");
                return Err(Failure {
                    diagnostic: located(self.sim.design().signal(*id).source.span(), message),
                    detail: json!({
                        "code":"mismatch", "phase":"expect", "path":path,
                        "expected":expected.to_binary(), "actual":actual.to_binary(),
                    }),
                });
            }
        }
        Ok(())
    }
}

struct Failure {
    diagnostic: Box<Diagnostic>,
    detail: Json,
}

impl Failure {
    fn runtime(e: RuntimeError, phase: &'static str) -> Self {
        let detail = match &e {
            RuntimeError::Assertion(f) => {
                json!({"code":"assertion","phase":phase,"path":f.path,"attempted_cycle":f.cycle})
            }
            RuntimeError::UniqueOverlap(f) => json!({"code":"runtime","phase":phase,"path":f.path}),
            _ => json!({"code":"runtime","phase":phase}),
        };
        Self {
            diagnostic: runtime(e),
            detail,
        }
    }

    fn response(&mut self, session: &Session<'_>) -> Json {
        let span = self.diagnostic.span;
        self.detail["message"] = self.diagnostic.message.clone().into();
        if let Some(location) = session.catalog.diagnostic_location(span) {
            self.detail["location"] = location;
        }
        json!({
            "ok":false,"terminal":true,"step":session.step,"cycle":session.sim.cycle(),
            "error":self.detail,
        })
    }
}

fn send(writer: &mut impl Write, response: Json) -> Result<()> {
    serde_json::to_writer(&mut *writer, &response).map_err(error)?;
    writer
        .write_all(b"\n")
        .and_then(|_| writer.flush())
        .map_err(error)
}

pub(super) fn run(snapshot: &AnalysisSnapshot, design: &SimDesign, args: &SimArgs) -> Result<()> {
    let logs = RefCell::new(Logs::default());
    let mut session = Session::new(design, snapshot, args)?;
    session
        .sim
        .set_log_sink(|line| logs.borrow_mut().push(line));
    let mut reader = io::stdin().lock();
    let mut writer = io::stdout().lock();
    send(&mut writer, session.ready(snapshot)?)?;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader
            .by_ref()
            .take(MAX_INTERACTIVE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(error)?;
        if n == 0 {
            return Ok(());
        }
        if n > MAX_INTERACTIVE_BYTES && !line.ends_with(b"\n") {
            reader.skip_until(b'\n').map_err(error)?;
            send(
                &mut writer,
                session.rejected("request exceeds 1 MiB".into()),
            )?;
            continue;
        }
        let response = match session.bind(&line) {
            Err(message) => session.rejected(message),
            Ok(Action::Close) => return send(&mut writer, json!({"ok":true})),
            Ok(Action::Describe(paths)) => session.catalog.describe(paths),
            Ok(Action::Memory { id, words }) => session.observe_memory(id, words),
            Ok(Action::Signals {
                prefix,
                offset,
                limit,
            }) => session.catalog.page(&prefix, offset, limit),
            Ok(Action::Peek(paths)) => session.observe_values(&paths),
            Ok(Action::Step(step)) => {
                let mut warnings = Warnings::default();
                let result = session.advance(step, &mut warnings);
                let attach = |response| warnings.attach(logs.take().attach(response));
                match result {
                    Ok(response) => attach(response),
                    Err(mut failure) => {
                        send(&mut writer, attach(failure.response(&session)))?;
                        return Err(failure.diagnostic);
                    }
                }
            }
        };
        send(&mut writer, response)?;
    }
}
