use super::{
    ConstMirStage, DrcStage, DriverFactsStage, EirBuildStage, EirFactsStage, EirStage,
    EirValidationStage, ElabStage, ElaborationOutput, MapIrStage,
};
use crate::{
    CompileError,
    const_mir::ConstMirBuilder,
    driver::{DriverDrcChecker, DriverFactsCollector},
    eir::{EirDesignComposer, EirFactCollector, EirValidator},
    hw::HwLowerer,
    map_ir::MapIrBuilder,
    metadata::{HardwareMetadata, HardwareMetadataLowerer},
};
use std::borrow::Cow;
use syl_hw::ParametricHwDesign;
use syl_sema::{OpaqueSummaryTable, TirAnalysis};
use syl_span::Diagnostic;

pub(super) enum StageInput<'a> {
    Tir(&'a TirAnalysis),
    Modules(&'a [&'a EirBuildStage]),
}

enum Goal {
    Hardware,
    AllStages,
}

enum Stop {
    Cancelled,
    Failed(Vec<CompileError>),
}

impl From<CompileError> for Stop {
    fn from(error: CompileError) -> Self {
        Self::Failed(vec![error])
    }
}

pub(super) struct StageRunner<'a, C: Fn() -> bool + ?Sized> {
    opaque_summaries: &'a OpaqueSummaryTable,
    cancellation: &'a C,
}

impl<'a, C: Fn() -> bool + ?Sized> StageRunner<'a, C> {
    pub(super) fn new(opaque_summaries: &'a OpaqueSummaryTable, cancellation: &'a C) -> Self {
        Self {
            opaque_summaries,
            cancellation,
        }
    }

    pub(super) fn compile_hwir(
        &self,
        tir: &TirAnalysis,
    ) -> Result<Option<ParametricHwDesign>, CompileError> {
        let mut output = ElaborationOutput::empty();
        match self.run(StageInput::Tir(tir), Goal::Hardware, &mut output) {
            Ok(()) => Ok(output.hwir),
            Err(Stop::Cancelled) => Ok(None),
            Err(Stop::Failed(errors)) => Err(errors
                .into_iter()
                .next()
                .expect("failed passes report at least one error")),
        }
    }

    pub(super) fn stage_output(&self, input: StageInput<'_>) -> ElaborationOutput {
        let mut output = ElaborationOutput::empty();
        if let Err(Stop::Failed(errors)) = self.run(input, Goal::AllStages, &mut output) {
            output
                .diagnostics
                .extend(errors.into_iter().map(Diagnostic::from));
        }
        output
    }

    fn checkpoint(&self) -> Result<(), Stop> {
        if (self.cancellation)() {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Publish each successful pass as it completes. A later failure or
    /// cancellation leaves exactly those results available for inspection.
    fn run(
        &self,
        input: StageInput<'_>,
        goal: Goal,
        output: &mut ElaborationOutput,
    ) -> Result<(), Stop> {
        self.checkpoint()?;
        let validated = match input {
            StageInput::Tir(tir) => {
                let const_mir = output.const_mir.insert(ConstMirPass::run(tir)?);
                self.checkpoint()?;
                let map_ir = output.map_ir.insert(MapIrPass::run(tir)?);
                self.checkpoint()?;
                // A cancellation raised by bounded static evaluation is not
                // a language diagnostic. Preserve the same partial stages as
                // cancellation at the preceding pass boundary.
                let stopped = std::cell::Cell::new(false);
                let result = EirBuildPass::run(tir, const_mir, map_ir, &|| {
                    let stop = (self.cancellation)();
                    stopped.set(stop);
                    stop
                });
                if stopped.get() {
                    return Err(Stop::Cancelled);
                }
                let build = output.eir_build.insert(result?);
                self.checkpoint()?;
                EirValidationPass::run(build)?
            }
            StageInput::Modules(stages) => {
                let build = output.eir_build.insert(module_stage::assemble(stages));
                EirValidationPass::run_modules(build, stages)?
            }
        };
        let validated = output.eir_validation.insert(validated);
        self.checkpoint()?;

        // A module query supplies its own summary table. Only a whole TIR
        // carries semantic summaries to merge with the compiler's overlay.
        let summaries = match input {
            StageInput::Modules(_) => Cow::Borrowed(self.opaque_summaries),
            StageInput::Tir(tir) if self.opaque_summaries.is_empty() => {
                Cow::Borrowed(tir.opaque_summaries())
            }
            StageInput::Tir(tir) => {
                Cow::Owned(tir.opaque_summaries().merged(self.opaque_summaries))
            }
        };
        let facts = output
            .eir_facts
            .insert(EirFactsPass::run(validated, &summaries)?);
        // Module composition has always published facts and EIR together.
        if matches!(input, StageInput::Tir(_)) {
            self.checkpoint()?;
        }
        let eir = output.eir.insert(EirComposePass::run(validated, facts));
        self.checkpoint()?;
        let drivers = output
            .driver_facts
            .insert(DriverFactsPass::run(eir, &summaries).map_err(Stop::Failed)?);
        self.checkpoint()?;
        output.drc = Some(DrcPass::run(eir, drivers, &summaries).map_err(Stop::Failed)?);
        self.checkpoint()?;

        // Metadata is an independent sidecar. Its diagnostics do not prevent
        // lowering a design that passed DRC.
        if matches!(goal, Goal::AllStages) {
            match HardwareMetadataPass::run(eir, drivers, summaries.into_owned()) {
                Ok(mut metadata) => {
                    metadata
                        .bindings
                        .clone_from(&output.eir_build.as_ref().expect("built design").bindings);
                    output.metadata = Some(metadata);
                }
                Err(error) => output.diagnostics.push(error.into()),
            }
            self.checkpoint()?;
        }
        output.hwir = Some(HwLoweringPass::run(eir)?);
        Ok(())
    }
}

#[non_exhaustive]
struct ConstMirPass;

impl ConstMirPass {
    fn run(tir: &TirAnalysis) -> Result<ConstMirStage, CompileError> {
        ConstMirBuilder::new(tir.design())
            .build()
            .map(ConstMirStage::new)
    }
}

#[non_exhaustive]
struct MapIrPass;

impl MapIrPass {
    fn run(tir: &TirAnalysis) -> Result<MapIrStage, CompileError> {
        MapIrBuilder::new(tir.design()).build().map(MapIrStage::new)
    }
}

#[non_exhaustive]
struct EirBuildPass;

impl EirBuildPass {
    fn run(
        tir: &TirAnalysis,
        const_mir: &ConstMirStage,
        map_ir: &MapIrStage,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<EirBuildStage, CompileError> {
        ElabStage::from_tir(tir.design(), None, cancelled)?.build_raw_eir(const_mir, map_ir)
    }

    fn run_module(
        tir: &TirAnalysis,
        const_mir: &ConstMirStage,
        map_ir: &MapIrStage,
        canonical_path: &[String],
    ) -> Result<EirBuildStage, CompileError> {
        ElabStage::from_tir(tir.design(), Some(canonical_path), &|| false)?
            .build_raw_eir_for_module(const_mir, map_ir, canonical_path)
    }
}

#[non_exhaustive]
struct EirValidationPass;

impl EirValidationPass {
    fn run(eir_build: &EirBuildStage) -> Result<EirValidationStage, CompileError> {
        EirValidator::new(eir_build.design.modules()).validate()?;
        Ok(EirValidationStage::new(eir_build))
    }

    fn run_modules(
        assembled: &EirBuildStage,
        stages: &[&EirBuildStage],
    ) -> Result<EirValidationStage, CompileError> {
        // Structural validation is module-local and independent of the names
        // chosen during assembly. Validate any raw input in its original arena.
        for stage in stages {
            if !stage.is_validated() {
                Self::run(stage)?;
            }
        }
        Ok(EirValidationStage::new(assembled))
    }
}

#[non_exhaustive]
struct EirFactsPass;

impl EirFactsPass {
    fn run(
        validated: &EirValidationStage,
        opaque_summaries: &OpaqueSummaryTable,
    ) -> Result<EirFactsStage, CompileError> {
        EirFactCollector::collect(validated.design.modules(), opaque_summaries)
            .map(EirFactsStage::new)
    }
}

#[non_exhaustive]
struct EirComposePass;

impl EirComposePass {
    fn run(validated: &EirValidationStage, eir_facts: &EirFactsStage) -> EirStage {
        EirStage::new(EirDesignComposer::compose(
            validated.design.clone(),
            eir_facts.facts.clone(),
        ))
    }
}

#[non_exhaustive]
struct DriverFactsPass;

impl DriverFactsPass {
    fn run(
        eir: &EirStage,
        opaque_summaries: &OpaqueSummaryTable,
    ) -> Result<DriverFactsStage, Vec<CompileError>> {
        DriverFactsCollector::new(&eir.design, opaque_summaries)
            .collect()
            .map(DriverFactsStage::new)
    }
}

#[non_exhaustive]
struct DrcPass;

impl DrcPass {
    fn run(
        eir: &EirStage,
        driver_facts: &DriverFactsStage,
        opaque_summaries: &OpaqueSummaryTable,
    ) -> Result<DrcStage, Vec<CompileError>> {
        DriverDrcChecker::new(&eir.design, &driver_facts.facts, opaque_summaries)
            .check_collect()
            .map(DrcStage::new)
    }
}

#[non_exhaustive]
struct HardwareMetadataPass;

impl HardwareMetadataPass {
    fn run(
        eir: &EirStage,
        driver_facts: &DriverFactsStage,
        opaque_summaries: OpaqueSummaryTable,
    ) -> Result<HardwareMetadata, CompileError> {
        HardwareMetadataLowerer::new(&driver_facts.facts).lower(&eir.design, opaque_summaries)
    }
}

#[non_exhaustive]
struct HwLoweringPass;

impl HwLoweringPass {
    fn run(eir: &EirStage) -> Result<ParametricHwDesign, CompileError> {
        HwLowerer::new(&eir.design).lower()
    }
}

#[path = "module_stage.rs"]
mod module_stage;

pub(super) use module_stage::{const_mir_stage, map_ir_stage, module_eir_stage};
