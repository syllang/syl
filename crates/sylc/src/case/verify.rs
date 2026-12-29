//! Replay only the captured prefix. The saved plan is never run here.
use super::{Failure, Instance, Location, TestCase, memory_digest, read::invalid};
use crate::{cli_error, project::Analysis};
use serde::Serialize;
use std::io::Write;
use syl_sim::{
    SimDesign,
    bench::{ReplayFailure, replay_stimulus},
};
use syl_span::{Diagnostic, Span};

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status {
    Reproduced,
    Passed,
    DifferentFailure,
    InputMismatch,
    Unreplayable,
    Invalid,
    Error,
}

pub(crate) struct Rejection {
    pub(super) status: Status,
    pub diagnostic: Box<Diagnostic>,
    pub(super) observed: Option<Box<ReplayFailure>>,
}

impl From<Rejection> for Box<Diagnostic> {
    fn from(value: Rejection) -> Self {
        value.diagnostic
    }
}

impl From<Box<Diagnostic>> for Rejection {
    fn from(diagnostic: Box<Diagnostic>) -> Self {
        Self {
            status: match diagnostic.code.as_deref() {
                Some("E_REPLAY_INPUT") => Status::Invalid,
                _ => Status::Error,
            },
            diagnostic,
            observed: None,
        }
    }
}

impl Rejection {
    fn new(status: Status, message: impl Into<String>) -> Self {
        Self {
            diagnostic: cli_error("E_REPLAY_MISMATCH", message),
            status,
            observed: None,
        }
    }

    pub(super) fn conflict(e: impl ToString) -> Self {
        Self::new(Status::InputMismatch, e.to_string())
    }

    // Keep the location of a missing or changed image declaration and any
    // related spans while preserving the replay diagnostic contract.
    fn input(mut diagnostic: Box<Diagnostic>) -> Self {
        diagnostic.code = Some("E_REPLAY_MISMATCH".into());
        Self {
            diagnostic,
            status: Status::InputMismatch,
            observed: None,
        }
    }

    fn observed(mut self, failure: ReplayFailure) -> Self {
        self.diagnostic.span = match &failure {
            ReplayFailure::Assertion { failure, .. } => failure.span,
            ReplayFailure::Mismatch { span, .. } => *span,
            ReplayFailure::Runtime { .. } => Span::default(),
        };
        self.observed = Some(Box::new(failure));
        self
    }
}

type Verification = Result<(ReplayFailure, String), Rejection>;

impl TestCase {
    /// CLI selectors for a case check the recorded specialization.
    pub(crate) fn validate_target(
        &self,
        top: Option<&str>,
        params: &[String],
    ) -> Result<(), Rejection> {
        if let Some(name) = top
            && name != self.top
            && name != self.instance.top()
            && name != self.instance.module()
        {
            return Err(Rejection::conflict(format!(
                "--top {name} conflicts with case top {}",
                self.instance.top()
            )));
        }
        let params = syl_session::instance::parse_parameters(params).map_err(invalid)?;
        for (name, value) in params {
            if self.instance.parameters().get(&name) != Some(&value) {
                return Err(Rejection::conflict(format!(
                    "--param {name} conflicts with the test case"
                )));
            }
        }
        Ok(())
    }

    /// Only consume the optional waveform if this returns the exact expected
    /// failure. The returned top is the native waveform scope, including any
    /// verified relocation. The writer includes the same provenance as sim.
    pub(crate) fn verified_replay(
        &self,
        analysis: &Analysis,
        wave: Option<&mut dyn Write>,
    ) -> Verification {
        self.check(analysis, false, wave)
    }

    pub(super) fn check(
        &self,
        analysis: &Analysis,
        compare_source: bool,
        wave: Option<&mut dyn Write>,
    ) -> Verification {
        let snapshot = &analysis.snapshot;
        let resources = &analysis.resources;
        let mismatch = |e| Rejection::input(crate::instance::diagnostic(e));
        let (current, edited) = match self.instance.verified_with_resources(snapshot, resources) {
            Ok(instance) => (instance, false),
            Err(_) if compare_source => (
                self.instance
                    .compare_sources_with_resources(snapshot, resources)
                    .map_err(mismatch)?,
                true,
            ),
            Err(e) => return Err(mismatch(e)),
        };
        // Keep short native names short. Only a verified move of a standalone
        // source can change a previously canonical module prefix.
        let top = if self.top == self.instance.top() {
            current.top()
        } else {
            &self.top
        };
        let hwir = snapshot.hwir().ok_or_else(crate::project::missing_graph)?;
        let design = SimDesign::from_hwir_with_images(hwir, top, current.parameters(), |path| {
            analysis.read_image(path)
        })
        .map_err(|e| Rejection::input(analysis.load_error(e)))?;
        let family = &design.families[design.instances[0].template.0];
        if family.module.join(".") != current.top() || &family.parameters != current.parameters() {
            return Err(Rejection::conflict(
                "case top or specialization does not match the verified instance",
            ));
        }
        if memory_digest(&design, &self.top) != self.memory_sha256 {
            return Err(Rejection::conflict(
                "loaded memory image differs from the captured test case",
            ));
        }
        if self.kind == "plan_only" {
            return Err(Rejection::new(
                Status::Unreplayable,
                format!(
                    "plan_only verdict requires the original plan. Save plan_json as plan.json and rerun sylc test SOURCE --plan plan.json --seed {} with the same project and resource options.",
                    self.seed
                ),
            ));
        }
        let mut writer = wave
            .map(|w| crate::trace::with_provenance(w, snapshot, &design))
            .transpose()
            .map_err(crate::project_error_io)?;
        let observed = replay_stimulus(
            &design,
            &self.stimulus,
            writer.as_mut().map(|w| w as &mut dyn Write),
        )
        .map_err(|e| {
            if e.field == "vcd" {
                cli_error("E_IO", e.to_string())
            } else {
                invalid(e)
            }
        })?;
        let Some(observed) = observed else {
            let message = if self.kind == "pass" {
                "this passing capture has no expected failure"
            } else {
                "the captured steps passed without the expected failure"
            };
            return Err(Rejection::new(Status::Passed, message));
        };
        if !self.matches(&observed, analysis, &design, &current) {
            let reason = match &observed {
                ReplayFailure::Assertion {
                    step,
                    phase,
                    failure,
                } => format!("step {step} ({phase}), {failure}"),
                ReplayFailure::Mismatch {
                    step,
                    cycle,
                    path,
                    expected,
                    observed,
                    ..
                } => format!(
                    "step {step}, cycle {cycle}, {path}: expected {expected}, observed {observed}"
                ),
                ReplayFailure::Runtime {
                    step,
                    phase,
                    message,
                    ..
                } => format!("step {step} ({phase}), {message}"),
            };
            return Err(Rejection::new(
                Status::DifferentFailure,
                format!("different first failure at {reason}"),
            )
            .observed(observed));
        }
        if edited {
            return Err(Rejection::conflict(
                "same failure observed on edited sources. Original inputs differ",
            )
            .observed(observed));
        }
        Ok((observed, top.into()))
    }

    fn matches(
        &self,
        observed: &ReplayFailure,
        analysis: &Analysis,
        design: &SimDesign,
        current: &Instance,
    ) -> bool {
        let Some(expected) = &self.expected else {
            return false;
        };
        let Some(path) = expected.path.as_deref() else {
            return false;
        };
        let (step, cycle, actual_path, span) = match observed {
            ReplayFailure::Assertion {
                step,
                phase,
                failure,
            } if self.kind == "assertion"
                && expected.phase == *phase
                && expected.message
                    == format!("cycle {}, {path}: {}", expected.cycle, failure.message) =>
            {
                (*step, failure.cycle, &failure.path, failure.span)
            }
            ReplayFailure::Mismatch {
                step,
                cycle,
                path,
                expected: want,
                observed: got,
                span,
            } if self.kind == "mismatch"
                && expected.expected.as_ref() == Some(want)
                && expected.observed.as_ref() == Some(got) =>
            {
                (*step, *cycle, path, *span)
            }
            _ => return false,
        };
        if step + 1 != self.stimulus.len()
            || Some(cycle) != self.replay_cycle
            || path
                .strip_prefix(&self.top)
                .zip(actual_path.strip_prefix(&design.instances[0].source.path))
                .is_none_or(|(a, b)| !a.starts_with('.') || a != b)
        {
            return false;
        }
        let Some(location) = Location::resolve(analysis, design, Some(actual_path), span) else {
            return false;
        };
        expected.same_location(location, self.instance.top(), current.top())
    }
}

impl Failure {
    fn same_location(&self, mut actual: Location, original: &str, current: &str) -> bool {
        // The source identity, basename and contents have already been
        // checked by Instance::verified. Rebase only that source's cells.
        if original != current
            && let Some((from, _)) = current.rsplit_once('.')
            && let Some((to, _)) = original.rsplit_once('.')
            && let Some((module, cell)) = actual.module.rsplit_once('.')
            && module == from
        {
            actual.module = format!("{to}.{cell}");
        }
        self.location.as_ref() == Some(&actual)
    }
}
