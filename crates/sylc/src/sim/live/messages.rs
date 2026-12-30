//! Bounded DUT output attached to one step, never to a later read.
use super::catalog::Catalog;
use serde_json::{Value as Json, json};
use syl_sim::UniqueOverlapViolation;

/// Retain a bounded prefix of complete DUT messages for one request,
/// including any messages produced before a terminal failure.
#[derive(Default)]
pub(super) struct Logs {
    lines: Vec<String>,
    bytes: usize,
    truncated: bool,
}

impl Logs {
    pub(super) fn push(&mut self, line: &str) {
        if self.truncated || self.lines.len() == 128 || line.len() > 65536 - self.bytes {
            self.truncated = true;
            return;
        }
        self.bytes += line.len();
        self.lines.push(line.into());
    }

    pub(super) fn attach(self, mut response: Json) -> Json {
        if self.truncated || !self.lines.is_empty() {
            response["logs"] = self.lines.into();
            response["logs_truncated"] = self.truncated.into();
        }
        response
    }
}

#[derive(Default)]
pub(super) struct Warnings {
    entries: Vec<Json>,
    bytes: usize,
    truncated: bool,
    last: Option<UniqueOverlapViolation>,
}

impl Warnings {
    pub(super) fn capture(
        &mut self,
        catalog: &Catalog<'_>,
        warnings: impl Iterator<Item = UniqueOverlapViolation>,
    ) {
        for warning in warnings {
            // Preserve the simulator's adjacent duplicate suppression even
            // though we drain the queue on each iteration of a repeat.
            if self.last.as_ref() == Some(&warning) {
                continue;
            }
            if self.truncated || self.entries.len() == 64 {
                self.truncated = true;
                break;
            }
            let item = json!({
                "code":"W_SIM_UNIQUE", "message":warning.to_string(),
                "cycle":warning.cycle, "path":warning.path,
                "location":catalog.diagnostic_location(warning.span),
            });
            // Account for array brackets on the first entry, then commas.
            let cost = item.to_string().len() + if self.entries.is_empty() { 2 } else { 1 };
            if cost > 65536 - self.bytes {
                self.truncated = true;
                break;
            }
            self.bytes += cost;
            self.entries.push(item);
            self.last = Some(warning);
        }
    }

    pub(super) fn attach(self, mut response: Json) -> Json {
        if self.truncated || !self.entries.is_empty() {
            response["warnings"] = self.entries.into();
            response["warnings_truncated"] = self.truncated.into();
        }
        response
    }
}
