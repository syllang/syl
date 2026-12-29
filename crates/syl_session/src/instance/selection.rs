//! Select and check hardware using the snapshot alone. Neither source-map
//! validation nor top specialization needs to open a manifest or an image.
use super::{AnalysisSnapshot, Bindings, InstanceError, Result};
use std::collections::BTreeMap;
use syl_elab::{ElaborationOutput, specialization};
use syl_hw::{HwSelection, ParametricHwModule};
use syl_span::{Diagnostic, DiagnosticSeverity};

fn unavailable(snapshot: &AnalysisSnapshot) -> InstanceError {
    let error = |d: &&Diagnostic| d.severity == DiagnosticSeverity::Error;
    let diagnostic = snapshot
        .diagnostics()
        .iter()
        .find(error)
        .cloned()
        .or_else(|| snapshot.semantic_diagnostics().iter().find(error).cloned());
    match diagnostic {
        Some(diagnostic) => InstanceError::Diagnostic(Box::new(diagnostic)),
        None => InstanceError::Invalid("missing hardware graph".into()),
    }
}

pub(super) fn select<'a>(
    snapshot: &'a AnalysisSnapshot,
    top: &str,
) -> Result<(&'a ElaborationOutput, HwSelection<'a>)> {
    let output = snapshot
        .hardware_output()
        .ok_or_else(|| unavailable(snapshot))?;
    let hwir = output.hwir().ok_or_else(|| unavailable(snapshot))?;
    let selection = hwir.select_top(top).map_err(|err| err.to_string())?;
    Ok((output, selection))
}

pub(super) fn bind(
    output: &ElaborationOutput,
    module: &ParametricHwModule,
    overrides: &Bindings,
) -> Result<(Bindings, BTreeMap<String, u64>)> {
    let bindings = specialization::bindings(module, overrides)?;
    output
        .check_instance(module.name(), &bindings)
        .map_err(InstanceError::Diagnostic)?;
    let mut widths = BTreeMap::new();
    for port in module.ports() {
        let width = specialization::dimension(port.width(), &bindings)
            .map_err(|err| format!("invalid width for {}.{}: {err}", module.name(), port.name()))?;
        widths.insert(port.name().to_owned(), u64::from(width));
    }
    Ok((bindings, widths))
}
