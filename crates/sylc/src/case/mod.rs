//! A test case records the instance and first failure alongside the actual
//! stimulus. A raw simulator trace is intentionally still an array of steps.
mod args;
mod read;
mod report;
mod verify;
pub(crate) use args::{Options, ReplayArgs};
pub(crate) use report::run;
pub(crate) use verify::Rejection;

use crate::{cli_error, diagnostics::source_position, project::Analysis, source_map::sha256};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use syl_session::instance::{Instance, InstanceMode};
use syl_sim::{
    SimDesign,
    bench::{StimulusStep, TestFailure, TestPlan, TestReport},
};
use syl_span::{Diagnostic, Span};

type Result<T> = std::result::Result<T, Box<Diagnostic>>;
const VERSION: u32 = 1;
// Plans already bound captures to 64 MiB. Leave room for the instance,
// diagnostics and exact source of a 4 MiB plan that needs its own runner.
const MAX_BYTES: usize = 96 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TestCase {
    schema_version: u32,
    pub instance: Instance,
    instance_sha256: String,
    pub memory_sha256: String,
    // Retain the spelling that determines native hierarchical signal paths.
    pub top: String,
    pub seed: u64,
    plan_sha256: String,
    #[serde(
        default,
        deserialize_with = "read::text",
        skip_serializing_if = "Option::is_none"
    )]
    plan_json: Option<String>,
    pub kind: String,
    original_steps: usize,
    #[serde(deserialize_with = "Option::deserialize")]
    pub replay_cycle: Option<u64>,
    #[serde(deserialize_with = "read::optional")]
    pub expected: Option<Failure>,
    #[serde(deserialize_with = "read::stimulus")]
    pub stimulus: Vec<StimulusStep>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sha256: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Failure {
    pub code: String,
    step: usize,
    iteration: u64,
    tick: u64,
    pub cycle: u64,
    pub phase: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub path: Option<String>,
    pub message: String,
    #[serde(deserialize_with = "read::optional")]
    pub location: Option<Location>,
    #[serde(deserialize_with = "Option::deserialize")]
    observer: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    transaction: Option<usize>,
    #[serde(deserialize_with = "Option::deserialize")]
    expected: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    observed: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Location {
    pub module: String,
    pub byte_start: usize,
    pub byte_end: usize,
    pub line: usize,
    pub column: usize,
}

impl Location {
    fn resolve(
        analysis: &Analysis,
        design: &SimDesign,
        path: Option<&str>,
        span: Span,
    ) -> Option<Self> {
        let snapshot = &analysis.snapshot;
        let file = snapshot.source_map().file(span.source)?;
        let (line, column) = source_position(file, span);
        let owner = design
            .assertions
            .iter()
            .map(|a| &a.source)
            .chain(design.signals.iter().map(|s| &s.source))
            .find(|s| Some(s.path.as_str()) == path && s.span() == span);
        let module = if let Some(source) = owner {
            let template = design.instances[source.instance.0].template;
            design.families[template.0].module.join(".")
        } else {
            snapshot
                .files()
                .iter()
                .find(|f| f.source_id() == span.source)?
                .module_path()
                .join(".")
        };
        Some(Self {
            module,
            byte_start: span.start,
            byte_end: span.end,
            line,
            column,
        })
    }
}

impl Failure {
    fn capture(analysis: &Analysis, design: &SimDesign, f: &TestFailure) -> Self {
        Self {
            code: f.code.into(),
            step: f.step,
            iteration: f.iteration,
            tick: f.tick,
            cycle: f.cycle,
            phase: f.phase.into(),
            path: f.path.clone(),
            message: f.message.clone(),
            location: f
                .span
                .and_then(|s| Location::resolve(analysis, design, f.path.as_deref(), s)),
            observer: f.observer.clone(),
            transaction: f.transaction,
            expected: f.expected.clone(),
            observed: f.observed.clone(),
        }
    }
}

// A bare memory declaration need not pin an image in the project. Hash the
// four-state words actually loaded, never reopen a filename from the case.
fn memory_digest(design: &SimDesign, captured_top: &str) -> String {
    // Version 1 case files cover external images only. Inline initializers
    // are already part of the captured source.
    hash_memory_contents(design, captured_top, |m| m.init_file.is_some())
}

// --mem-init can overlay even a bare or inline-initialized declaration.
// Use the same encoding as case replay, after all overlays have been applied.
pub(crate) fn live_memory_digest(design: &SimDesign) -> String {
    hash_memory_contents(design, &design.instances[0].source.path, |m| {
        m.init_file.is_some() || !m.initial.is_empty()
    })
}

fn hash_memory_contents(
    design: &SimDesign,
    captured_top: &str,
    include: impl Fn(&syl_sim::SimMem) -> bool,
) -> String {
    let mut hash = Sha256::new();
    for memory in design.memories.iter().filter(|m| include(m)) {
        // A standalone move can change the canonical module prefix. Keep
        // the recorded spelling, including for memories in child cells.
        let path = &memory.source.path;
        let relative = path
            .strip_prefix(&design.instances[0].source.path)
            .unwrap_or(path);
        hash.update(((captured_top.len() + relative.len()) as u64).to_le_bytes());
        hash.update(captured_top);
        hash.update(relative);
        hash.update(memory.width.to_le_bytes());
        hash.update(memory.depth.to_le_bytes());
        hash.update((memory.initial.len() as u64).to_le_bytes());
        for (address, value) in &memory.initial {
            hash.update(address.to_le_bytes());
            hash.update(value.to_binary());
        }
    }
    format!("{:x}", hash.finalize())
}

fn encoding_error(e: impl ToString) -> Box<Diagnostic> {
    cli_error("E_TEST_PLAN", e.to_string())
}

impl TestCase {
    // Detect accidental edits, including cycle, phase and stimulus changes.
    // This checksum is not authentication. Replay also checks the experiment.
    fn checksum(&self) -> Result<String> {
        let mut hash = Sha256::new();
        serde_json::to_writer(&mut hash, self).map_err(encoding_error)?;
        Ok(format!("{:x}", hash.finalize()))
    }
}

pub(crate) fn export(
    analysis: &Analysis,
    design: &SimDesign,
    plan: &TestPlan,
    bytes: Vec<u8>,
    report: &mut TestReport,
) -> Result<String> {
    let instance = Instance::resolve_with_resources(
        &analysis.snapshot,
        &report.top,
        plan.parameters(),
        InstanceMode::Concrete,
        &analysis.resources,
    )
    .map_err(crate::instance::diagnostic)?;
    if instance.parameters() != &report.params {
        return Err(encoding_error(
            "instance parameters differ from the simulated design",
        ));
    }
    let replay = report
        .replay
        .as_ref()
        .ok_or_else(|| encoding_error("missing captured stimulus"))?;
    let mut case = TestCase {
        schema_version: VERSION,
        instance_sha256: instance.digest(),
        instance,
        memory_sha256: memory_digest(design, &report.top),
        top: report.top.clone(),
        seed: report.seed,
        plan_sha256: sha256(&bytes),
        // Keep the exact validated document, including whitespace, so its
        // hash and original JSON locations survive extraction on another host.
        plan_json: (replay.kind == "plan_only")
            .then(|| String::from_utf8(bytes))
            .transpose()
            .map_err(encoding_error)?,
        kind: replay.kind.into(),
        original_steps: replay.original_steps,
        replay_cycle: replay.cycle,
        expected: report
            .failure
            .as_deref()
            .map(|f| Failure::capture(analysis, design, f)),
        stimulus: std::mem::take(&mut report.stimulus),
        sha256: String::new(),
    };
    case.sha256 = case.checksum()?;
    let mut text = serde_json::to_string(&case).map_err(encoding_error)?;
    text.push('\n');
    if text.len() > MAX_BYTES {
        return Err(encoding_error("test case exceeds 96 MiB"));
    }
    Ok(text)
}
