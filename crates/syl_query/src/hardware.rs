//! Opt-in inspection of a standalone saved design in an editor snapshot.
//! Only source inputs from the current analysis are authoritative here.
//! Manifest and resource resolution belong to a trusted project host.
use syl_session::{
    AnalysisSnapshot,
    instance::{Instance, InstanceError, InstanceMode},
};

/// Resolve the actual top (including relocation) and effective bindings.
/// This performs the same strict v1 comparison as the compiler. Unsaved
/// overlays count as source changes. Never open paths from the request.
pub fn inspection_target(
    snapshot: &AnalysisSnapshot,
    saved: &Instance,
) -> Result<Instance, InstanceError> {
    if saved.mode() != InstanceMode::Concrete {
        return Err(InstanceError::Invalid(
            "inspection requires a concrete instance".into(),
        ));
    }
    if !saved.resources().is_empty() {
        return Err(InstanceError::Invalid(
            "resource-backed inspection requires project verification".into(),
        ));
    }
    saved.verified(snapshot, None)
}
