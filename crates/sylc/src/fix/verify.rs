//! Check an isolated overlay, then exercise the edited output on the exact
//! top-level instance. A passing plan about a different signal cannot qualify.
use super::{Result, read_file, stale};
use crate::{cli_error, diagnostics::project_error, project::missing_graph, sim};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};
use syl_session::{AnalysisHost, AnalysisSnapshot, DiagnosticEdit, DocumentUri, DocumentVersion};
use syl_sim::bench::{MAX_PLAN_BYTES, RunOptions, TestPlan};

pub(super) fn staged(
    host: &mut AnalysisHost,
    original: &AnalysisSnapshot,
    edit: &DiagnosticEdit,
    path: &Path,
) -> Result<Value> {
    let uri = DocumentUri::new(edit.uri());
    host.open_document(
        uri.clone(),
        edit.preview().to_owned(),
        DocumentVersion::new(1),
    );
    let snapshot = host.snapshot();
    host.close_document(&uri);
    let staged = snapshot.map_err(project_error)?;
    validate_sources(original, &staged, edit)?;
    if !staged.diagnostics().is_empty() || !staged.semantic_diagnostics().is_empty() {
        return Err(cli_error(
            "E_FIX_RECHECK",
            "the edited project did not pass a clean recheck",
        ));
    }
    simulate(&staged, edit, path)
}

fn validate_sources(
    original: &AnalysisSnapshot,
    staged: &AnalysisSnapshot,
    edit: &DiagnosticEdit,
) -> Result<()> {
    let before: BTreeMap<_, _> = original.files().iter().map(|f| (f.uri(), f)).collect();
    if before.len() != staged.files().len() {
        return Err(stale());
    }
    let mut changed = false;
    for file in staged.files() {
        let original_file = before.get(file.uri()).ok_or_else(stale)?;
        let expected = if file.uri_str() == edit.uri() {
            changed = true;
            edit.preview()
        } else {
            original
                .source_map()
                .file(original_file.source_id())
                .ok_or_else(stale)?
                .text()
        };
        let actual = staged
            .source_map()
            .file(file.source_id())
            .ok_or_else(stale)?;
        if file.module_path() != original_file.module_path() || actual.text() != expected {
            return Err(stale());
        }
    }
    changed.then_some(()).ok_or_else(stale)
}

fn simulate(snapshot: &AnalysisSnapshot, edit: &DiagnosticEdit, path: &Path) -> Result<Value> {
    let bytes = read_file(path, MAX_PLAN_BYTES)?;
    let error = |e| cli_error("E_TEST_PLAN", format!("{}: {e}", path.display()));
    let plan = TestPlan::parse(&bytes).map_err(error)?;
    let hwir = snapshot.hwir().ok_or_else(missing_graph)?;
    let design = plan.design(hwir).map_err(sim::design_error)?;
    let (module, output) = edit.target();
    if !design
        .instance_families()
        .iter()
        .any(|family| family.module == module && family.members.contains(&syl_sim::InstanceId(0)))
    {
        return Err(cli_error(
            "E_FIX_UNVERIFIED",
            format!("the test plan must select {} as its top", module.join(".")),
        ));
    }
    if design.memories.iter().any(|mem| mem.init_file.is_some()) {
        return Err(cli_error(
            "E_FIX_UNVERIFIED",
            "external memory files are outside the source snapshot",
        ));
    }
    let bench = plan.compile(&design).map_err(error)?;
    let report = bench
        .run(RunOptions {
            seed: None,
            capture: true,
            minimize: false,
        })
        .map_err(error)?;
    if let Some(f) = report.failure {
        return Err(cli_error(
            f.code,
            format!(
                "{} step {} iteration {} tick {} ({}): {}",
                report.top, f.step, f.iteration, f.tick, f.phase, f.message
            ),
        ));
    }
    let observations = report
        .stimulus
        .iter()
        .filter_map(|step| step.expect.get(output))
        .filter(|value| !value.is_empty() && value.bytes().all(|b| matches!(b, b'0' | b'1')))
        .count();
    if report.status != "PASS"
        || report.replay.as_ref().is_none_or(|r| r.kind != "pass")
        || report.checks == 0
        || observations == 0
    {
        return Err(cli_error(
            "E_FIX_UNVERIFIED",
            format!(
                "the test plan must pass replay and check a concrete expected value of {output}"
            ),
        ));
    }
    if bytes != read_file(path, MAX_PLAN_BYTES)? {
        return Err(stale());
    }
    Ok(json!({
        "status": report.status, "plan_sha256": format!("{:x}", Sha256::digest(&bytes)),
        "top": report.top, "seed": report.seed, "ticks": report.ticks,
        "cycles": report.cycles, "assertions": report.assertions, "checks": report.checks,
        "observations": observations, "replay": "pass",
    }))
}
