//! Per-module stage entry points. The design query composes their EIR.

use super::{ConstMirPass, EirBuildPass, EirValidationPass, MapIrPass};
use crate::CompileError;
use crate::eir::{EirModule, EirRawDesign};
use crate::pipeline::{ConstMirStage, EirBuildStage, MapIrStage};
use syl_sema::TirAnalysis;

pub(crate) fn const_mir_stage(tir: &TirAnalysis) -> Result<ConstMirStage, CompileError> {
    ConstMirPass::run(tir)
}

pub(crate) fn map_ir_stage(tir: &TirAnalysis) -> Result<MapIrStage, CompileError> {
    MapIrPass::run(tir)
}

/// Elaborates one owner identified by its canonical path.
///
/// Stub and companion cells stay in the elaboration program for `place` and
/// `inplace` resolution, without being lowered as separate top-level modules.
pub(crate) fn module_eir_stage(
    tir: &TirAnalysis,
    const_mir: &ConstMirStage,
    map_ir: &MapIrStage,
    canonical_path: &[String],
) -> Result<EirBuildStage, CompileError> {
    let mut stage = EirBuildPass::run_module(tir, const_mir, map_ir, canonical_path)?;
    let _ = EirValidationPass::run(&stage)?;
    stage.mark_validated();
    Ok(stage)
}

/// Name disambiguation rewrites instance targets, so keep a single owned
/// copy of the modules and leave the cached inputs untouched.
pub(super) fn assemble(stages: &[&EirBuildStage]) -> EirBuildStage {
    let mut modules = Vec::with_capacity(stages.iter().map(|stage| stage.module_count()).sum());
    for stage in stages {
        modules.extend_from_slice(stage.design.modules());
    }
    let mut stage = EirBuildStage::new(EirRawDesign::new(EirModule::disambiguate(modules)));
    stage.bindings = stages
        .iter()
        .flat_map(|s| s.bindings.iter().cloned())
        .collect();
    stage.bindings.sort_by(|a, b| a.owner.cmp(&b.owner));
    stage
}
