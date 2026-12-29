//! Explicit dependency operations. No command here compiles or executes IP.
mod git;

use crate::{cli_error, diagnostics::project_error, output::write_stdout};
use clap::{Args, ValueEnum};
use std::{fmt::Write as _, path::Path};
use syl_session::ProjectManifest;
use syl_span::Diagnostic;

#[derive(Debug, PartialEq, Eq, Args)]
#[command(
    after_help = "For a private HTTPS CA, set GIT_SSL_CAINFO to a trusted CA bundle.\nThe bundle path may be absolute or relative to the invoking directory."
)]
pub(crate) struct Options {
    #[arg(value_enum, default_value_t = Action::Check)]
    action: Action,
    /// Print the portable schema v1 graph and SHA-256 pins on stdout.
    #[arg(long)]
    json: bool,
    /// Never start Git. Use only local packages and previously locked snapshots.
    #[arg(long)]
    offline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Action {
    /// Read and verify the entire dependency graph without changing any files.
    Check,
    /// Populate missing Git snapshots only for revisions already in syl.lock.
    Fetch,
    /// Acquire new Git pins, accept reviewed local changes and write syl.lock.
    Update,
}

pub(crate) fn run(
    options: &Options,
    manifest: Option<&Path>,
    cwd: &Path,
) -> Result<(), Box<Diagnostic>> {
    let path = match manifest {
        Some(path) => path.to_owned(),
        None => ProjectManifest::discover(cwd)
            .map_err(project_error)?
            .ok_or_else(|| cli_error("E_CLI", "no syl.toml found, pass --manifest PATH"))?,
    };
    let manifest = match (options.action, options.offline) {
        (Action::Check, _) | (Action::Fetch, true) => ProjectManifest::load(&path),
        (Action::Fetch, false) => ProjectManifest::fetch_dependencies(&path, git::fetch),
        (Action::Update, true) => ProjectManifest::update_lockfile(&path),
        (Action::Update, false) => ProjectManifest::update_lockfile_with(&path, git::fetch),
    }
    .map_err(project_error)?;
    let lock = manifest.dependency_lock();
    let mut output = String::new();
    if options.json {
        output = serde_json::to_string(lock).map_err(|e| cli_error("E_PROJECT", e.to_string()))?;
        output.push('\n');
    } else {
        for (alias, package) in &lock.dependencies {
            writeln!(output, "{alias} -> {package}").unwrap();
        }
        for package in &lock.packages {
            writeln!(
                output,
                "{} {} ({})",
                package.name, package.version, package.path
            )
            .unwrap();
            if let (Some(git), Some(rev)) = (&package.git, &package.rev) {
                writeln!(output, "  {git} @ {rev}").unwrap();
            }
            for (alias, target) in &package.dependencies {
                writeln!(output, "  {alias} -> {target}").unwrap();
            }
        }
        writeln!(
            output,
            "{} packages, {} IP files",
            lock.packages.len(),
            manifest.ip_files().len()
        )
        .unwrap();
    }
    write_stdout(&output)
}
