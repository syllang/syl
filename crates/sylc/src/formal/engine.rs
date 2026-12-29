//! SymbiYosys owns the solver process tree. Also guard the launcher itself in
//! case a tool fails before SBY starts its timeout or writes a status file.
use super::{
    harness::Harness,
    memory::CoverMemories,
    plan::{Goal, Mode, Plan},
    witness::Trace,
};
use serde::Serialize;
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, BufRead},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};
use syl_sim::SimDesign;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status {
    Proved,
    Bounded,
    Covered,
    Failed,
    Unreached,
    Unknown,
    Timeout,
    MissingTool,
    Error,
}

impl Status {
    pub fn error_code(self) -> Option<&'static str> {
        match self {
            Self::Proved | Self::Bounded | Self::Covered => None,
            Self::Failed => Some("E_FORMAL_ASSERTION"),
            Self::Unreached => Some("E_FORMAL_UNREACHED"),
            Self::Unknown => Some("E_FORMAL_UNKNOWN"),
            Self::Timeout => Some("E_FORMAL_TIMEOUT"),
            Self::MissingTool => Some("E_FORMAL_TOOL"),
            Self::Error => Some("E_FORMAL_ENGINE"),
        }
    }
}

#[derive(Debug, Serialize)]
pub(super) struct Outcome {
    pub status: Status,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_cycle: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unspecified_initial_memory_bits: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solver_witness: Option<&'static str>,
}

impl Mode {
    pub fn witness(self) -> &'static str {
        match self {
            Self::Cover => "run/engine_0/trace0.yw",
            Self::Prove | Self::Bmc => "run/engine_0/trace.yw",
        }
    }

    pub fn base_log(self) -> &'static str {
        match self {
            Self::Prove => "run/engine_0/logfile_basecase.txt",
            Self::Bmc | Self::Cover => "run/engine_0/logfile.txt",
        }
    }
}

impl Outcome {
    fn new(status: Status, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            cover_cycle: None,
            unspecified_initial_memory_bits: None,
            solver_witness: None,
        }
    }
}

pub(super) struct Job<'a> {
    plan: &'a Plan,
    dir: &'a Path,
    path: OsString,
    start: Instant,
    pub legacy_sby: bool,
}

fn engine_error(err: impl std::fmt::Display) -> Outcome {
    Outcome::new(
        Status::Error,
        format!("SymbiYosys job failed ({err}). See the SBY logs"),
    )
}

impl<'a> Job<'a> {
    pub fn prepare(plan: &'a Plan, dir: &'a Path) -> Result<Self, Outcome> {
        let cwd = env::current_dir().map_err(engine_error)?;
        let paths: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .map(|p| cwd.join(p))
            .collect();
        for tool in ["sby", "yosys", "yosys-smtbmc", plan.solver.executable()] {
            if !paths.iter().any(|p| executable(&p.join(tool))) {
                return Err(Outcome::new(
                    Status::MissingTool,
                    format!("required tool {tool} is missing from PATH"),
                ));
            }
        }
        let mut job = Self {
            plan,
            dir,
            path: env::join_paths(&paths).map_err(engine_error)?,
            start: Instant::now(),
            legacy_sby: false,
        };
        if plan.cover_with_assertions() {
            // Starting with 0.55 SBY removes $assert in cover mode unless
            // explicitly requested. Older releases reject this option.
            let log = "sby-version.log";
            let exit = job.launch(&["--version"], log)?;
            let version = fs::read_to_string(dir.join(log)).map_err(engine_error)?;
            job.legacy_sby = legacy_sby(&version)
                .filter(|_| exit.success())
                .ok_or_else(|| {
                    engine_error("cannot identify SBY version for cover, see sby-version.log")
                })?;
        }
        Ok(job)
    }

    pub fn run(self, design: &SimDesign, harness: &Harness) -> Outcome {
        match self.launch(&["-d", "run", "formal.sby"], "sby.log") {
            Ok(exit) => {
                classify(self.plan, design, self.dir, exit, harness).unwrap_or_else(engine_error)
            }
            Err(outcome) => outcome,
        }
    }

    fn launch(&self, args: &[&str], log: &str) -> Result<ExitStatus, Outcome> {
        let log = fs::File::create_new(self.dir.join(log)).map_err(engine_error)?;
        let mut command = Command::new("sby");
        command
            .args(args)
            .current_dir(self.dir)
            .env("PATH", &self.path)
            .env_remove("YOSYS")
            .env_remove("SMTBMC")
            .stdin(Stdio::null())
            .stderr(log.try_clone().map_err(engine_error)?)
            .stdout(log);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn().map_err(engine_error)?;
        let limit = Duration::from_secs(self.plan.timeout_seconds.into())
            .saturating_sub(self.start.elapsed());
        wait(&mut child, limit)
            .map_err(engine_error)?
            .ok_or_else(|| timeout(self.plan))
    }
}

fn legacy_sby(version: &str) -> Option<bool> {
    // Also accept packaged and git revisions such as v0.51-6-gff98e51.
    let release = version.trim().strip_prefix("SBY v")?;
    if release.contains(['\r', '\n']) {
        return None;
    }
    let (major, rest) = release.split_once('.')?;
    let minor = rest.split(['.', '-', '+']).next()?;
    Some((major.parse::<u32>().ok()?, minor.parse::<u32>().ok()?) < (0, 55))
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
            || ["exe", "cmd", "bat"]
                .iter()
                .any(|ext| path.with_extension(ext).is_file())
    }
}

fn wait(child: &mut Child, limit: Duration) -> io::Result<Option<ExitStatus>> {
    let start = Instant::now();
    loop {
        if let Some(exit) = child.try_wait()? {
            return Ok(Some(exit));
        }
        let remaining = limit.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(Duration::from_millis(20)));
    }
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process_group};
        // SBY handles TERM by shutting down its own solver process groups.
        // Keep the child unreaped until the final group signal to avoid PID reuse.
        let group = Pid::from_child(child);
        let _ = kill_process_group(group, Signal::TERM);
        thread::sleep(Duration::from_millis(200));
        let _ = kill_process_group(group, Signal::KILL);
    }
    let _ = child.kill();
    child.wait()?;
    Ok(None)
}

fn timeout(plan: &Plan) -> Outcome {
    Outcome::new(
        Status::Timeout,
        format!(
            "SymbiYosys timed out after {} seconds",
            plan.timeout_seconds
        ),
    )
}

fn classify(
    plan: &Plan,
    design: &SimDesign,
    dir: &Path,
    exit: ExitStatus,
    harness: &Harness,
) -> io::Result<Outcome> {
    let status = fs::read_to_string(dir.join("run/status"))?;
    let parts: Vec<_> = status.split_whitespace().collect();
    let inconsistent =
        || io::Error::other(format!("inconsistent SBY status {status:?} and {exit}"));
    let [name, code, _time] = parts.as_slice() else {
        return Err(inconsistent());
    };
    let code = code.parse::<i32>().map_err(|_| inconsistent())?;
    if exit.code() != Some(code) {
        return Err(inconsistent());
    }
    match (*name, code) {
        ("UNKNOWN", 4) => Ok(Outcome::new(Status::Unknown, "SymbiYosys returned UNKNOWN")),
        ("TIMEOUT", 8) => Ok(timeout(plan)),
        ("ERROR", 16) => Err(io::Error::other("SBY reported ERROR")),
        ("FAIL", 2) => {
            let log = fs::read_to_string(dir.join(plan.mode.base_log()))?;
            if plan.properties.is_some() {
                if !log.trim_end().ends_with("Status: failed") {
                    return Err(io::Error::other("missing or contradictory SMTBMC result"));
                }
                verify_model(plan, design, dir, harness)?;
            }
            if log.contains("Assert failed in SylFormalHarness:") {
                let witness = plan.mode.witness();
                if !dir.join(witness).is_file() {
                    return Err(io::Error::other("missing assertion counterexample"));
                }
                let mut out =
                    Outcome::new(Status::Failed, format!("assertion failed. See {witness}"));
                out.solver_witness = Some(witness);
                if plan.mode == Mode::Cover {
                    out.cover_cycle = cover_cycle(plan, &log, harness);
                }
                Ok(out)
            } else if plan.mode == Mode::Cover && log.contains("Unreached cover statement") {
                Ok(Outcome::new(
                    Status::Unreached,
                    format!("goal not reached within {} cycles", plan.depth),
                ))
            } else {
                Err(io::Error::other(
                    "SBY failure without an assertion or unreached cover goal",
                ))
            }
        }
        ("PASS", 0) => verify_pass(plan, design, dir, harness),
        _ => Err(inconsistent()),
    }
}

fn cover_cycle(plan: &Plan, log: &str, harness: &Harness) -> Option<u32> {
    log.lines()
        .find_map(|line| line.split_once("Reached cover statement in step "))
        .and_then(|(_, tail)| tail.split_once(" at SylFormalHarness: "))
        .and_then(|(n, event)| {
            let location = event.split_whitespace().next()?;
            if let Some(Goal::Property { name }) = &plan.goal {
                let site = harness.property(location)?;
                if site.kind != "cover"
                    || site.path.strip_prefix("property.") != Some(name.as_str())
                {
                    return None;
                }
            } else {
                location.strip_prefix("harness.sv:")?;
            }
            n.parse().ok()
        })
        .filter(|n| *n > plan.environment.reset_cycles() && *n <= plan.depth)
}

fn verify_model(
    plan: &Plan,
    design: &SimDesign,
    dir: &Path,
    harness: &Harness,
) -> io::Result<CoverMemories> {
    let run = dir.join("run");
    let model = fs::File::open(run.join("model/design_smt2.smt2"))?;
    let mut assertions = 0;
    let mut covers = 0;
    let mut assumptions = 0;
    let mut memories = CoverMemories::default();
    let mut origins = std::collections::BTreeSet::new();
    for line in io::BufReader::new(model).lines() {
        let line = line?;
        if plan.mode == Mode::Cover
            && !design.memories.is_empty()
            && let Some(declaration) = line.strip_prefix("; yosys-smt2-witness ")
        {
            memories.observe(declaration)?;
        }
        let Some((kind, fields)) = line
            .strip_prefix("; yosys-smt2-")
            .and_then(|s| s.split_once(' '))
        else {
            continue;
        };
        match kind {
            "assert" => assertions += 1,
            "cover" => covers += 1,
            // Exclude the implicit formalff clock constraint. All user
            // assumptions originate in our harness.
            "assume" if fields.contains(" harness.sv:") => assumptions += 1,
            _ => continue,
        }
        // Counts alone cannot distinguish a duplicated check from a missing one.
        if let Some(origin) = fields
            .split_whitespace()
            .next_back()
            .and_then(|s| harness.property(s))
            && (kind != origin.kind || !origins.insert(&origin.path))
        {
            return Err(io::Error::other(
                "inconsistent SMT model host property sources",
            ));
        }
    }
    if origins.len() != harness.origins.len() {
        return Err(io::Error::other(
            "SMT model is missing host property sources",
        ));
    }
    if assertions != plan.assertions.len()
        || covers != usize::from(plan.goal.is_some())
        || assumptions != plan.assumptions()
    {
        return Err(io::Error::other(
            "SMT model does not contain the expected assertions, covers and assumptions",
        ));
    }
    Ok(memories)
}

fn verify_pass(
    plan: &Plan,
    design: &SimDesign,
    dir: &Path,
    harness: &Harness,
) -> io::Result<Outcome> {
    let run = dir.join("run");
    let summary = fs::read_to_string(run.join("PASS"))?;
    let memories = verify_model(plan, design, dir, harness)?;
    let engine = format!(
        "engine_0 (smtbmc --presat {}) returned pass",
        plan.solver.name()
    );
    let engines = match plan.mode {
        Mode::Prove => &[" for basecase", " for induction"][..],
        Mode::Bmc | Mode::Cover => &[""][..],
    };
    for suffix in engines {
        let expected = format!("{engine}{suffix}");
        if !summary.lines().any(|l| l == expected) {
            return Err(io::Error::other("missing successful SMTBMC result"));
        }
    }
    let log = fs::read_to_string(dir.join(plan.mode.base_log()))?;
    if !log.trim_end().ends_with("Status: passed") || log.contains("Assert failed") {
        return Err(io::Error::other("missing or contradictory SMTBMC result"));
    }
    if plan.mode == Mode::Cover {
        let cycle = cover_cycle(plan, &log, harness)
            .ok_or_else(|| io::Error::other("missing post-reset cover event"))?;
        // The registered cover becomes visible one SMT state after the
        // sampled edge. A truncated or malformed trace cannot certify a hit.
        let path = dir.join(plan.mode.witness());
        let witness = Trace::read(&path)?;
        let words = memories.initial_words(&path.with_extension("vcd"))?;
        let (steps, unspecified) = witness
            .validate_cover(design, &plan.environment, &words)
            .map_err(|err| io::Error::other(err.message))?;
        if steps as u64 != u64::from(cycle) + 1 {
            return Err(io::Error::other(
                "cover witness length disagrees with the event",
            ));
        }
        let mut out = Outcome::new(Status::Covered, format!("goal reached at cycle {cycle}"));
        out.cover_cycle = Some(cycle);
        out.unspecified_initial_memory_bits = (unspecified != 0).then_some(unspecified);
        out.solver_witness = Some(plan.mode.witness());
        return Ok(out);
    }
    if plan.assertions.is_empty() {
        return Err(io::Error::other("no safety properties in the SMT model"));
    }
    for kind in ["assumptions", "assertions"] {
        if !log.contains(&format!("Checking {kind} in step {}..", plan.depth)) {
            return Err(io::Error::other(format!(
                "SMTBMC stopped before checking {kind} at the requested depth"
            )));
        }
    }
    if plan.mode == Mode::Bmc {
        Ok(Outcome::new(
            Status::Bounded,
            format!(
                "no counterexample in {} cycles (bounded check only)",
                plan.depth
            ),
        ))
    } else {
        let induction = fs::read_to_string(run.join("engine_0/logfile_induction.txt"))?;
        if !summary
            .lines()
            .any(|l| l == "successful proof by k-induction.")
            || !induction.contains("Temporal induction successful.")
            || !induction.trim_end().ends_with("Status: passed")
        {
            return Err(io::Error::other("missing induction proof"));
        }
        Ok(Outcome::new(
            Status::Proved,
            "assertions proved by k-induction",
        ))
    }
}
