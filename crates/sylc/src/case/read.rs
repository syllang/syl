//! Accept only bounded, named records. The embedded instance and plan are
//! data. Neither one is an instruction to find or load source files.
use super::{InstanceMode, MAX_BYTES, Result, StimulusStep, TestCase, TestPlan, VERSION, sha256};
use crate::{cli_error, strict_json::Object};
use serde::{
    Deserialize, Deserializer,
    de::{self, SeqAccess, Visitor},
};
use std::{
    fmt, fs,
    io::{BufReader, Read},
    path::Path,
};
use syl_span::Diagnostic;

const MAX_STEPS: usize = 64 * 1024 * 1024 / 128;

pub(super) fn invalid(message: impl ToString) -> Box<Diagnostic> {
    cli_error("E_REPLAY_INPUT", message.to_string())
}

pub(super) fn optional<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    Option::<Object<T>>::deserialize(d).map(|v| v.map(|o| o.0))
}

pub(super) fn text<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

pub(super) fn stimulus<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Vec<StimulusStep>, D::Error> {
    struct Capture;
    impl<'de> Visitor<'de> for Capture {
        type Value = Vec<StimulusStep>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a bounded list of native test steps")
        }
        fn visit_seq<S: SeqAccess<'de>>(
            self,
            mut seq: S,
        ) -> std::result::Result<Self::Value, S::Error> {
            let mut result = Vec::new();
            let mut budget = 64 * 1024 * 1024usize;
            while let Some(step) = seq.next_element::<StimulusStep>()? {
                let cost =
                    128 + 64 * step.clocks.len() + 640 * (step.drive.len() + step.expect.len());
                budget = budget
                    .checked_sub(cost)
                    .ok_or_else(|| de::Error::custom("capture exceeds 64 MiB"))?;
                result.push(step);
            }
            Ok(result)
        }
    }
    d.deserialize_seq(Capture)
}

impl TestCase {
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let io_error = |e| invalid(format!("cannot read test case {}: {e}", path.display()));
        let file = fs::File::open(path).map_err(io_error)?;
        let size = file.metadata().map_err(io_error)?.len();
        if size > MAX_BYTES as u64 {
            return Err(invalid("test case exceeds 96 MiB"));
        }
        let mut reader = BufReader::new(file).take(MAX_BYTES as u64 + 1);
        let Object(mut case) = serde_json::from_reader::<_, Object<Self>>(&mut reader)
            .map_err(|e| invalid(format!("invalid test case {}: {e}", path.display())))?;
        if reader.limit() == 0 {
            return Err(invalid("test case exceeds 96 MiB"));
        }
        if case.schema_version != VERSION {
            return Err(invalid(format!(
                "unsupported test case schema version {}",
                case.schema_version
            )));
        }
        if case.instance.mode() != InstanceMode::Concrete
            || case.instance.digest() != case.instance_sha256
        {
            return Err(invalid("test case requires an intact concrete instance"));
        }
        let digest = std::mem::take(&mut case.sha256);
        if digest != case.checksum()? {
            return Err(invalid("test case checksum mismatch"));
        }
        case.sha256 = digest;
        case.validate()?;
        Ok(case)
    }

    // The failure uses the plan's native root. A copied observation may
    // instead name the saved top, even when the declaration is in a child.
    fn declares_observation(&self, plan: &TestPlan, signal: &str) -> bool {
        let Some(relative) = signal
            .strip_prefix(&self.top)
            .and_then(|s| s.strip_prefix('.'))
        else {
            return false;
        };
        plan.top() == self.top
            && !relative.is_empty()
            && plan.observations().values().any(|path| {
                path == signal
                    || path == relative
                    || path
                        .strip_prefix(self.instance.top())
                        .and_then(|s| s.strip_prefix('.'))
                        == Some(relative)
            })
    }

    fn validate(&self) -> Result<()> {
        let digest =
            |s: &str| s.len() == 64 && s.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'));
        if self.top.is_empty()
            || !digest(&self.memory_sha256)
            || !digest(&self.plan_sha256)
            || self.stimulus.is_empty()
            || !(self.stimulus.len()..=MAX_STEPS).contains(&self.original_steps)
        {
            return Err(invalid("invalid top, input digest or captured step count"));
        }
        if self.expected.as_ref().is_some_and(|f| {
            f.tick >= self.original_steps as u64
                || !matches!(
                    f.phase.as_str(),
                    "drive" | "pre" | "rising" | "falling" | "post" | "finish"
                )
        }) {
            return Err(invalid("invalid original failure sample"));
        }
        let invalid_verdict = || invalid("inconsistent test case verdict, phase or replay cycle");
        match (
            self.kind.as_str(),
            self.expected.as_ref(),
            self.replay_cycle,
            self.plan_json.as_deref(),
        ) {
            ("pass", None, None, None) if self.stimulus.len() == self.original_steps => Ok(()),
            ("plan_only", Some(f), None, Some(plan))
                if self.stimulus.len() == self.original_steps
                    && matches!(
                        f.code.as_str(),
                        "E_TEST_TIMEOUT"
                            | "E_TEST_EXPECT"
                            | "E_TEST_MONITOR"
                            | "E_TEST_SCOREBOARD"
                            | "E_TEST_EMPTY"
                            | "E_TEST_COVERAGE"
                            | "E_TEST_UNKNOWN"
                            | "E_TEST_UNIQUE"
                            | "E_TEST_RUNTIME"
                    ) =>
            {
                if sha256(plan.as_bytes()) != self.plan_sha256 {
                    return Err(invalid("plan checksum mismatch"));
                }
                let plan = TestPlan::parse(plan.as_bytes()).map_err(invalid)?;
                if matches!(f.code.as_str(), "E_TEST_EXPECT" | "E_TEST_MONITOR") {
                    // Only a declared observation can make a direct mismatch
                    // unavailable to a port-only player.
                    let signal = f.path.as_deref().ok_or_else(invalid_verdict)?;
                    if !self.declares_observation(&plan, signal)
                        || f.location.is_none()
                        || f.expected.is_none()
                        || f.observed.is_none()
                        || !(f.phase == "post" || (f.code == "E_TEST_MONITOR" && f.phase == "pre"))
                    {
                        return Err(invalid_verdict());
                    }
                }
                Ok(())
            }
            (kind, Some(f), Some(_), None) if f.path.is_some() && f.location.is_some() => {
                let last = self.stimulus.last().ok_or_else(invalid_verdict)?;
                let valid = match kind {
                    "assertion" => {
                        f.code == "E_TEST_ASSERT"
                            && matches!(f.phase.as_str(), "drive" | "rising" | "falling")
                            && (f.phase == "drive" || !last.clocks.is_empty())
                            && f.expected.is_none()
                            && f.observed.is_none()
                    }
                    "mismatch" => {
                        let valid_phase = match f.code.as_str() {
                            "E_TEST_EXPECT" | "E_TEST_TIMEOUT" => f.phase == "post",
                            "E_TEST_MONITOR" | "E_TEST_SCOREBOARD" => {
                                f.phase == "post" || (f.phase == "pre" && last.clocks.is_empty())
                            }
                            _ => false,
                        };
                        valid_phase && f.expected.is_some() && f.observed.is_some()
                    }
                    _ => false,
                };
                valid.then_some(()).ok_or_else(invalid_verdict)
            }
            _ => Err(invalid_verdict()),
        }
    }
}
