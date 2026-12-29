//! A hardware assertion aborts before a rising update. A scheduled output
//! expectation observes the result of a completed pulse. Keep those identities
//! and ticks separate, including after shrinking a test case.
use super::{
    super::{Links, Result, error, links::Source},
    stream::Side,
};
use serde::Serialize;
use syl_sim::{AssertionFailure, SimDesign, bench::ReplayFailure};
use syl_span::Span;

pub(super) enum Failure {
    Assertion(AssertionFailure),
    Expectation {
        cycle: u64,
        path: String,
        span: Span,
        expected: String,
        observed: String,
    },
}

#[derive(Serialize)]
pub(super) struct Assertion {
    id: usize,
    module: String,
    path: String,
    message: String,
    source: Source,
    original_cycle: u64,
    cycle: u64,
    phase: &'static str,
    native_tick: String,
    peer_tick: String,
}

#[derive(Serialize)]
pub(super) struct Expectation {
    path: String,
    expected: String,
    observed: String,
    source: Source,
    original_cycle: u64,
    cycle: u64,
    phase: &'static str,
    native_tick: String,
    peer_tick: String,
}

impl Failure {
    pub fn from_case(failure: ReplayFailure, final_pulse: bool) -> Result<Self> {
        match failure {
            ReplayFailure::Assertion {
                phase: "rising",
                failure,
                ..
            } => Ok(Self::Assertion(failure)),
            ReplayFailure::Mismatch {
                cycle,
                path,
                span,
                expected,
                observed,
                ..
            } if cycle > 0 && final_pulse => Ok(Self::Expectation {
                cycle,
                path,
                span,
                expected,
                observed,
            }),
            _ => Err(error(
                "trace evidence requires a rising assertion or an output expectation after a clock pulse. Use sylc replay --case to inspect other phases",
            )),
        }
    }

    pub fn cycle(&self) -> u64 {
        match self {
            Self::Assertion(f) => f.cycle,
            Self::Expectation { cycle, .. } => *cycle,
        }
    }

    pub fn span(&self) -> Span {
        match self {
            Self::Assertion(f) => f.span,
            Self::Expectation { span, .. } => *span,
        }
    }

    pub fn expected_port(&self) -> Option<&str> {
        match self {
            Self::Assertion(_) => None,
            Self::Expectation { path, .. } => Some(path),
        }
    }

    pub fn check(&self, native: &Side<'_>, links: &Links<'_>) -> Result<()> {
        if let Self::Expectation {
            path,
            observed,
            span,
            ..
        } = self
            && (links.span(path) != *span || native.value(path)?.to_binary() != *observed)
        {
            return Err(error(
                "native final sample does not identify the failed output expectation",
            ));
        }
        Ok(())
    }

    pub fn locate(
        self,
        original_cycle: u64,
        ticks: (u64, u64),
        design: &SimDesign,
        source: Source,
    ) -> Result<(Option<Assertion>, Option<Expectation>)> {
        let native_tick = ticks.0.to_string();
        let peer_tick = ticks.1.to_string();
        match self {
            Self::Assertion(f) => {
                let id = f.assert_id.0;
                let origin = design
                    .assertions
                    .get(id)
                    .map(|a| &a.source)
                    .filter(|s| s.path == f.path && s.span() == f.span)
                    .ok_or_else(|| error("assertion does not identify its instantiated source"))?;
                let template = design.instances[origin.instance.0].template;
                let assertion = Assertion {
                    id,
                    module: design.families[template.0].module.join("."),
                    path: f.path,
                    message: f.message,
                    source,
                    original_cycle,
                    cycle: f.cycle,
                    phase: "rising_pre_update",
                    native_tick,
                    peer_tick,
                };
                Ok((Some(assertion), None))
            }
            Self::Expectation {
                path,
                expected,
                observed,
                cycle,
                ..
            } => {
                let expectation = Expectation {
                    path,
                    expected,
                    observed,
                    source,
                    original_cycle,
                    cycle,
                    phase: "after_falling",
                    native_tick,
                    peer_tick,
                };
                Ok((None, Some(expectation)))
            }
        }
    }
}

impl Assertion {
    pub fn render(&self) -> String {
        format!(
            "Native replay hit {} on rise {} (original {}), before register updates at tick {}. The peer clock rose at tick {}.\n{}  {} bytes {}..{}\n",
            self.path,
            self.cycle,
            self.original_cycle,
            self.native_tick,
            self.peer_tick,
            self.message,
            self.source.location.uri,
            self.source.location.byte_start,
            self.source.location.byte_end,
        )
    }
}

impl Expectation {
    pub fn render(&self) -> String {
        format!(
            "Native replay expected {} on {} but observed {} after fall {} (original {}) at tick {}. The peer clock fell at tick {}.\n{} bytes {}..{}\n",
            self.expected,
            self.path,
            self.observed,
            self.cycle,
            self.original_cycle,
            self.native_tick,
            self.peer_tick,
            self.source.location.uri,
            self.source.location.byte_start,
            self.source.location.byte_end,
        )
    }
}
