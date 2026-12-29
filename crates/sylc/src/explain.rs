//! Offline diagnostic explanations with executable, illustrative corrections.
mod catalog;
mod debug;
mod hardware;
mod packages;
mod registers;
mod verification;

use crate::cli_error;
use serde::Serialize;
use serde_json::json;
use syl_span::Diagnostic;

pub(crate) const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, PartialEq, Eq, clap::Args)]
pub(crate) struct Options {
    /// A code listed in diagnostics.explainable_codes by `sylc capabilities --json`.
    code: String,
    /// Write a versioned explanation and example to stdout.
    #[arg(long)]
    json: bool,
}

struct Explanation {
    code: &'static str,
    summary: &'static str,
    suggestion: &'static str,
    example: Example,
}

#[derive(Serialize)]
struct Example {
    args: &'static [&'static str],
    /// A command-line correction replaces the original argument list.
    #[serde(skip_serializing_if = "Option::is_none")]
    after_args: Option<&'static [&'static str]>,
    severity: &'static str,
    file: &'static str,
    before: &'static str,
    after: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    supporting_file: Option<Fixture>,
    #[serde(skip_serializing_if = "<[Fixture]>::is_empty")]
    additional_files: &'static [Fixture],
}

#[derive(Serialize)]
struct Fixture {
    file: &'static str,
    contents: &'static str,
}

fn entries() -> impl Iterator<Item = &'static Explanation> {
    catalog::ENTRIES
        .iter()
        .chain(hardware::ENTRIES)
        .chain(verification::ENTRIES)
        .chain(debug::ENTRIES)
        .chain(packages::ENTRIES)
        .chain(registers::ENTRIES)
}

pub(crate) fn codes() -> Vec<&'static str> {
    let mut codes: Vec<_> = entries().map(|entry| entry.code).collect();
    codes.sort_unstable();
    codes
}

pub(crate) fn render(options: &Options) -> Result<String, Box<Diagnostic>> {
    let Some(entry) = entries().find(|entry| entry.code == options.code) else {
        return Err(cli_error(
            "E_EXPLAIN",
            format!(
                "no explanation available for {:?}. List supported codes with `sylc capabilities --json`.",
                options.code
            ),
        ));
    };
    let Explanation {
        code,
        summary,
        suggestion,
        example,
    } = entry;
    if options.json {
        let report = json!({
            "schema_version": SCHEMA_VERSION,
            "code": code,
            "summary": summary,
            "suggestion": suggestion,
            "example": example,
        });
        return Ok(format!("{report}\n"));
    }
    let support = example
        .supporting_file
        .iter()
        .chain(example.additional_files)
        .map(|file| format!("Supporting file {}\n{}\n", file.file, file.contents))
        .collect::<String>();
    if let Some(after_args) = example.after_args {
        return Ok(format!(
            "{code} — {summary}\n\n{suggestion}\n\n{support}Example in {}\n{}\nReproduce with `sylc {}`.\nVerify with `sylc {}`.\n",
            example.file,
            example.before,
            example.args.join(" "),
            after_args.join(" ")
        ));
    }
    Ok(format!(
        "{code} — {summary}\n\n{suggestion}\n\n{support}Example in {}\n{}\nOne possible correction\n{}\nVerify with `sylc {}`.\n",
        example.file,
        example.before,
        example.after,
        example.args.join(" ")
    ))
}
