mod inputs;
mod recording;
mod response;
mod step;
mod transport;

use crate::{Bits, Design, Error, IntoBits, Result, error::protocol};
use recording::Recorder;
pub use recording::RecordingReport;
pub use response::{Direction, Polarity, Port, Signal, Warning};
use response::{Messages, Reply};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};
pub use step::{Sample, Step};
use transport::Pipe;

/// Options for a new interactive session.
#[derive(Debug, Clone)]
#[must_use]
pub struct Simulator<'a> {
    design: &'a Design,
    timeout: Duration,
    args: Vec<OsString>,
    record: Option<PathBuf>,
}

impl<'a> Simulator<'a> {
    pub(crate) fn new(design: &'a Design) -> Self {
        Self {
            design,
            timeout: Duration::from_secs(30),
            args: Vec::new(),
            record: None,
        }
    }

    /// Set the deadline for the greeting and each exchange (default 30 seconds).
    pub fn timeout(mut self, duration: Duration) -> Self {
        self.timeout = duration;
        self
    }

    /// Reject overlapping true guards in a unique selection.
    pub fn strict_unique(mut self) -> Self {
        self.args.push("--strict-unique".into());
        self
    }

    /// Reject unknown outputs and sampled assertion conditions.
    pub fn fail_on_x(mut self) -> Self {
        self.args.push("--fail-on-x".into());
        self
    }

    /// Overlay a memory image when starting the session.
    pub fn mem_init(mut self, memory: &str, file: impl AsRef<Path>) -> Self {
        let mut value = OsString::from(format!("{memory}="));
        value.push(file.as_ref());
        self.args.push("--mem-init".into());
        self.args.push(value);
        self
    }

    /// Record accepted requests, responses and the first terminal failure to a
    /// new file in the calling process. Its parent directory must exist.
    /// Use [`Simulator::replay`] to verify it.
    pub fn record(mut self, path: impl AsRef<Path>) -> Self {
        self.record = Some(path.as_ref().to_owned());
        self
    }

    fn launch(&self) -> Result<Session> {
        let mut cmd = self.design.command("sim")?;
        cmd.arg("--interactive").args(&self.args);
        let (pipe, hello) = Pipe::open(&mut cmd, self.timeout)?;
        let (top, ports) = response::ready(&hello)?;
        if matches!(&self.design.selection, crate::design::Selection::Top(name) if name != &top)
            || hello["strict_unique"] != self.args.iter().any(|arg| arg == "--strict-unique")
            || hello["fail_on_x"] != self.args.iter().any(|arg| arg == "--fail-on-x")
        {
            return Err(protocol(
                "simulator launched with a different top or options",
            ));
        }
        Ok(Session {
            hello,
            pipe: Some(pipe),
            top,
            ports,
            cycle: 0,
            steps: 0,
            recorder: None,
            messages: Messages::default(),
            inputs: inputs::Inputs::default(),
        })
    }

    /// Instantiate the design. No reset is performed automatically.
    pub fn open(self) -> Result<Session> {
        let mut session = self.launch()?;
        if let Some(path) = self.record {
            session.recorder = Some(Recorder::create(&path, &session.hello)?);
        }
        Ok(session)
    }
}

/// A live, four-state reference simulation.
///
/// Each method waits for its own response. A validation failure is recoverable.
/// An assertion failure, mismatch, timeout or protocol error ends the session.
/// Call [`Session::close`] to check for shutdown errors. Dropping the session
/// also reaps the process.
pub struct Session {
    hello: Value,
    pipe: Option<Pipe>,
    top: String,
    ports: Vec<Port>,
    cycle: u64,
    steps: u64,
    recorder: Option<Recorder>,
    messages: Messages,
    inputs: inputs::Inputs,
}

fn clock_group(clocks: impl IntoIterator<Item = impl Into<String>>) -> Result<Vec<String>> {
    let names = clocks.into_iter().map(Into::into).collect::<Vec<_>>();
    if names.is_empty() {
        return Err(Error::Invalid("a pulse requires at least one clock".into()));
    }
    Ok(names)
}

impl Session {
    /// The complete v1 greeting, including source and memory identities.
    pub fn greeting(&self) -> &Value {
        &self.hello
    }

    /// The actual root prefix used for full paths.
    pub fn top(&self) -> &str {
        &self.top
    }

    /// All physical top ports of this instance.
    pub fn ports(&self) -> &[Port] {
        &self.ports
    }

    /// Number of committed rising-edge groups.
    pub fn cycle(&self) -> u64 {
        self.cycle
    }

    /// Number of attempted steps, including settles, excluding rejected requests.
    pub fn step_count(&self) -> u64 {
        self.steps
    }

    /// Messages from the last accepted step request, including all repeats.
    pub fn logs(&self) -> &[String] {
        &self.messages.logs
    }

    /// Whether the simulator dropped messages from the last step request.
    pub fn logs_truncated(&self) -> bool {
        self.messages.logs_truncated
    }

    /// Diagnostics such as overlapping unique guards in the last step request.
    pub fn warnings(&self) -> &[Warning] {
        &self.messages.warnings
    }

    /// Whether the warning list of the last step request was truncated.
    pub fn warnings_truncated(&self) -> bool {
        self.messages.warnings_truncated
    }

    /// Whether this session is still accepting requests.
    pub fn is_open(&self) -> bool {
        self.pipe.is_some()
    }

    /// Resolve an exact top port, full path or top-relative path.
    pub fn describe(&mut self, path: &str) -> Result<Signal> {
        self.describe_many([path])?
            .pop()
            .ok_or_else(|| protocol("missing signal description"))
    }

    /// Resolve several names in request order without advancing the simulation.
    pub fn describe_many(
        &mut self,
        paths: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<Vec<Signal>> {
        let paths = paths.into_iter().map(Into::into).collect::<Vec<_>>();
        let req = json!({"op":"describe","paths":paths});
        let Reply::Signals(signals, _) = self.exchange(&req, None)? else {
            return Err(protocol("expected signal descriptions"));
        };
        Ok(signals)
    }

    /// List signals by full or top-relative prefix. An empty prefix lists all signals.
    pub fn signals(&mut self, prefix: &str) -> Result<Vec<Signal>> {
        let mut signals = Vec::new();
        let mut offset = 0;
        loop {
            let req = json!({"op":"signals","prefix":prefix,"offset":offset,"limit":128});
            let Reply::Signals(page, next) = self.exchange(&req, None)? else {
                return Err(protocol("expected a signal page"));
            };
            signals.extend(page);
            match next {
                Some(index) => offset = index,
                None => return Ok(signals),
            }
        }
    }

    /// Apply simultaneous drives, pulses, reads and checks in one transaction.
    /// Dotted input names are resolved with read-only metadata queries on first use.
    pub fn apply(&mut self, step: Step) -> Result<Sample> {
        let request = self.prepare(step)?;
        self.sample(&request)
    }

    /// Drive a physical input or its exact dotted path and settle without pulsing a clock.
    pub fn poke(&mut self, port: &str, value: impl IntoBits) -> Result<()> {
        self.apply(Step::new().drive(port, value)).map(|_| ())
    }

    /// Check a post-settle value without an explicit pulse.
    pub fn expect(&mut self, path: &str, value: impl IntoBits) -> Result<()> {
        self.apply(Step::new().expect(path, value)).map(|_| ())
    }

    /// Read one settled signal. A first read settles once without pulsing any clocks.
    pub fn peek(&mut self, path: &str) -> Result<Bits> {
        let mut result = self.peek_many([path])?;
        result
            .values
            .remove(path)
            .ok_or_else(|| protocol(format!("missing {path}")))
    }

    /// Read several signals at the same sample. After the first settle this is a pure read.
    pub fn peek_many(
        &mut self,
        paths: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<Sample> {
        let paths = paths.into_iter().map(Into::into).collect::<Vec<_>>();
        if self.steps == 0 {
            self.apply(paths.into_iter().fold(Step::new(), Step::read))
        } else {
            self.sample(&json!({"op":"peek","read":paths}))
        }
    }

    /// Read one memory word at a zero-based 32-bit word address.
    pub fn memory(&mut self, path: &str, address: usize) -> Result<Bits> {
        self.read_memory(path, address, 1)?
            .pop()
            .ok_or_else(|| protocol("missing memory word"))
    }

    /// Read 1 to 256 consecutive words in ascending address order.
    ///
    /// Memory reads work immediately after launch. They never settle logic,
    /// check outputs, pulse clocks or change the step and cycle counters.
    pub fn read_memory(&mut self, path: &str, address: usize, count: usize) -> Result<Vec<Bits>> {
        if !(1..=256).contains(&count) {
            return Err(Error::Invalid("memory count must be in 1..=256".into()));
        }
        let address = u32::try_from(address)
            .map_err(|_| Error::Invalid("memory address must fit in 32 bits".into()))?;
        let req = json!({"op":"memory","path":path,"address":address,"count":count});
        match self.exchange(&req, None)? {
            Reply::Memory(words) => Ok(words),
            _ => Err(protocol("expected memory words")),
        }
    }

    fn unique(&self, kind: &str, include: impl Fn(&Port) -> bool) -> Result<String> {
        let mut ports = self.ports.iter().filter(|p| include(p));
        match (ports.next(), ports.next()) {
            (Some(port), None) => Ok(port.name.clone()),
            _ => Err(Error::Invalid(format!(
                "expected exactly one {kind}, select it explicitly"
            ))),
        }
    }

    /// Pulse the only top clock once.
    pub fn step(&mut self) -> Result<()> {
        self.steps(1)
    }

    /// Pulse the only top clock `count` times in a single request.
    pub fn steps(&mut self, count: u32) -> Result<()> {
        let clock = self.unique("clock", |p| p.clock)?;
        self.apply(Step::new().clock(clock).repeat(count))
            .map(|_| ())
    }

    /// Pulse named clocks simultaneously.
    pub fn step_on(&mut self, clocks: impl IntoIterator<Item = impl Into<String>>) -> Result<()> {
        self.steps_on(clocks, 1)
    }

    /// Repeat a nonempty group of simultaneous clocks in one request.
    pub fn steps_on(
        &mut self,
        clocks: impl IntoIterator<Item = impl Into<String>>,
        count: u32,
    ) -> Result<()> {
        self.apply(Step::new().clocks(clock_group(clocks)?).repeat(count))
            .map(|_| ())
    }

    /// Assert the unique reset for one pulse of the unique clock, then release and settle.
    pub fn reset(&mut self) -> Result<()> {
        self.reset_cycles(1)
    }

    /// Assert the unique reset for the requested number of pulses, then release and settle.
    /// With zero pulses, assert and release without selecting any clock. Only
    /// asynchronous resets take effect without an active edge.
    pub fn reset_cycles(&mut self, count: u32) -> Result<()> {
        let rst = self.unique("reset", |p| p.reset.is_some())?;
        let clock = (count > 0)
            .then(|| self.unique("clock", |p| p.clock))
            .transpose()?;
        self.reset_on(&rst, clock, count)
    }

    /// Assert a selected reset with the declared polarity, pulse only the
    /// selected clocks together, then release it without an extra pulse.
    /// Supply an empty clock list for a reset with zero pulses.
    pub fn reset_on(
        &mut self,
        reset: &str,
        clocks: impl IntoIterator<Item = impl Into<String>>,
        count: u32,
    ) -> Result<()> {
        let active = self
            .ports
            .iter()
            .find(|p| p.name == reset)
            .and_then(|p| p.reset)
            .ok_or_else(|| Error::Invalid(format!("unknown reset {reset}")))?
            == Polarity::High;
        let assertion = Step::new().drive(reset, active);
        let assertion = if count == 0 {
            if clocks.into_iter().next().is_some() {
                return Err(Error::Invalid(
                    "a zero-pulse reset requires an empty clock list".into(),
                ));
            }
            assertion
        } else {
            assertion.clocks(clock_group(clocks)?).repeat(count)
        };
        self.apply(assertion)?;
        self.poke(reset, !active)
    }

    /// Test the current state and then pulse the unique clock at most `limit` times.
    /// The predicate can read several signals or drive the next inputs.
    /// Returns the number of pulses needed.
    pub fn wait_until(
        &mut self,
        limit: u32,
        condition: impl FnMut(&mut Self) -> Result<bool>,
    ) -> Result<u32> {
        self.wait(limit, condition, Self::step)
    }

    /// Like [`Self::wait_until`], but pulse only the named clocks on each iteration.
    pub fn wait_until_on(
        &mut self,
        clocks: impl IntoIterator<Item = impl Into<String>>,
        limit: u32,
        condition: impl FnMut(&mut Self) -> Result<bool>,
    ) -> Result<u32> {
        let pulse = self.prepare(Step::new().clocks(clock_group(clocks)?))?;
        self.wait(limit, condition, |dut| dut.sample(&pulse).map(|_| ()))
    }

    fn wait(
        &mut self,
        limit: u32,
        mut condition: impl FnMut(&mut Self) -> Result<bool>,
        pulse: impl Fn(&mut Self) -> Result<()>,
    ) -> Result<u32> {
        for elapsed in 0..=limit {
            if condition(self)? {
                return Ok(elapsed);
            }
            if elapsed != limit {
                pulse(self)?;
            }
        }
        Err(Error::Wait {
            steps: limit,
            cycle: self.cycle,
        })
    }

    /// Close the simulator, check the process exit, and finish the recording.
    pub fn close(mut self) -> Result<()> {
        self.finish()
    }

    fn finish(&mut self) -> Result<()> {
        if let Some(mut pipe) = self.pipe.take() {
            let response = pipe.request(&json!({"op":"close"}))?;
            if response["ok"] != true {
                return Err(protocol("simulator refused shutdown"));
            }
            pipe.finish(true)?;
            if let Some(recorder) = self.recorder.take() {
                recorder.complete()?;
            }
        }
        Ok(())
    }

    fn sample(&mut self, request: &Value) -> Result<Sample> {
        match self.exchange(request, None)? {
            Reply::Sample(sample) => Ok(sample),
            _ => Err(protocol("expected a sample")),
        }
    }

    fn exchange(&mut self, request: &Value, expected: Option<&Value>) -> Result<Reply> {
        // Keep the pipe only after a complete response or a known preflight
        // rejection. Never resend a request whose commit state is unknown.
        let mut pipe = self.pipe.take().ok_or(Error::Closed)?;
        let response = match pipe.request(request) {
            Err(e @ Error::Invalid(_)) => {
                self.pipe = Some(pipe);
                return Err(e);
            }
            other => other?,
        };
        if expected.is_some_and(|want| *want != response) {
            return Err(Error::Recording(format!(
                "response differed after step {}",
                self.steps
            )));
        }
        let problem = match response["ok"].as_bool() {
            Some(true) => None,
            Some(false) => Some(response::failure(&response)?),
            None => return Err(protocol("missing response status")),
        };
        if let Some(failure) = &problem
            && !failure.terminal
        {
            if failure.code != "invalid"
                || (failure.step, failure.cycle) != (self.steps, self.cycle)
            {
                return Err(protocol("inconsistent validation rejection"));
            }
            self.pipe = Some(pipe);
            return Err(Error::Simulation(Box::new(failure.clone())));
        }
        if request["op"] == "step" {
            self.messages = Messages::deserialize(&response).map_err(protocol)?;
        }
        if let Some(ref mut recorder) = self.recorder {
            recorder.append(request, &response)?;
        }
        if let Some(failure) = problem {
            self.steps = failure.step;
            self.cycle = failure.cycle;
            pipe.finish(false)?;
            if let Some(recorder) = self.recorder.take() {
                recorder.complete()?;
            }
            return Err(Error::Simulation(Box::new(failure)));
        }
        let reply = response::parse(response, request, (self.steps, self.cycle), &self.top)?;
        if let Reply::Sample(sample) = &reply {
            self.steps = sample.step;
            self.cycle = sample.cycle;
        }
        self.pipe = Some(pipe);
        Ok(reply)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // Preserve the completed prefix on a host assertion without
            // waiting for the normal request timeout if the tool hangs.
            if self.recorder.is_none() {
                return;
            }
            if let Some(pipe) = self.pipe.as_mut() {
                pipe.limit_timeout(Duration::from_millis(500));
            }
        }
        let _ = self.finish();
    }
}
