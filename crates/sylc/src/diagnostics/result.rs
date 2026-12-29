//! The process result is independent of command-specific stdout documents.
use super::{Report, cli_error};
use crate::output::write_stdout;
use clap::error::{ContextKind, ContextValue, ErrorKind};
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct Outcome<'a> {
    status: &'static str,
    pub(crate) exit_code: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<&'a Usage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    test_status: Option<crate::runner::Status>,
}

#[derive(Serialize)]
pub(super) struct Usage {
    kind: &'static str,
    arguments: Vec<String>,
    conflicts_with: Vec<String>,
    values: Vec<String>,
    valid_values: Vec<String>,
}

impl Report {
    pub(crate) fn from_clap(error: clap::Error) -> Self {
        let mut report = Self::default();
        if error.use_stderr() {
            report.usage = Some(Usage::new(&error));
            report
                .diagnostics
                .push(*cli_error("E_USAGE", error.to_string().trim_end()));
        } else if let Err(diagnostic) = write_stdout(&error.to_string()) {
            // Help and version are successful requests unless stdout fails.
            report.diagnostics.push(*diagnostic);
        }
        report
    }

    pub(crate) fn outcome(&self) -> Outcome<'_> {
        let (status, exit_code) = if self.usage.is_some() {
            ("usage_error", 2)
        } else if self.has_errors() {
            ("failure", 1)
        } else {
            ("success", 0)
        };
        Outcome {
            status,
            exit_code,
            usage: self.usage.as_ref(),
            test_status: self.test_status,
        }
    }
}

impl Usage {
    // Keep machine categories independent of Clap's formatted messages.
    fn new(error: &clap::Error) -> Self {
        let kind = match error.kind() {
            ErrorKind::UnknownArgument => "unknown_argument",
            ErrorKind::InvalidSubcommand => "invalid_subcommand",
            ErrorKind::MissingRequiredArgument => "missing_argument",
            ErrorKind::MissingSubcommand => "missing_subcommand",
            ErrorKind::ArgumentConflict => "argument_conflict",
            ErrorKind::InvalidValue | ErrorKind::ValueValidation => "invalid_value",
            ErrorKind::NoEquals => "missing_equals",
            ErrorKind::TooManyValues | ErrorKind::TooFewValues | ErrorKind::WrongNumberOfValues => {
                "value_count"
            }
            ErrorKind::InvalidUtf8 => "invalid_utf8",
            _ => "other",
        };
        let context = |key| match error.get(key) {
            Some(ContextValue::Strings(values)) => values.clone(),
            Some(ContextValue::String(value)) => vec![value.clone()],
            _ => Vec::new(),
        };
        let mut arguments = context(ContextKind::InvalidArg);
        arguments.extend(context(ContextKind::InvalidSubcommand));
        let mut valid_values = context(ContextKind::ValidValue);
        valid_values.extend(context(ContextKind::ValidSubcommand));
        Self {
            kind,
            arguments,
            conflicts_with: context(ContextKind::PriorArg),
            values: context(ContextKind::InvalidValue),
            valid_values,
        }
    }
}
