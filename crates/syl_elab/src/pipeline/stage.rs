use super::{ConstMirStage, EirBuildStage, MapIrStage};
use crate::{CompileError, eir::build::Elaborator, program::ElabProgram, tir::TirDesign};

#[non_exhaustive]
pub struct ElabStage {
    program: ElabProgram,
    bindings: Vec<crate::assembly::Binding>,
}

impl ElabStage {
    pub(super) fn from_tir(
        tir: &TirDesign,
        only: Option<&[String]>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, CompileError> {
        let mut program = ElabProgram::from_tir(tir);
        let bindings = crate::assembly::install(tir, &mut program, only, cancelled)?;
        Ok(Self { program, bindings })
    }

    fn build_stage(&self, design: crate::eir::EirRawDesign) -> EirBuildStage {
        let mut stage = EirBuildStage::new(design);
        stage.bindings.clone_from(&self.bindings);
        stage
    }

    pub fn build_raw_eir(
        &self,
        const_mir: &ConstMirStage,
        map_ir: &MapIrStage,
    ) -> Result<EirBuildStage, CompileError> {
        Elaborator::new(&self.program, &const_mir.program, &map_ir.program)
            .build_raw_design()
            .map(|design| self.build_stage(design))
    }

    pub(super) fn build_raw_eir_for_module(
        &self,
        const_mir: &ConstMirStage,
        map_ir: &MapIrStage,
        canonical_path: &[String],
    ) -> Result<EirBuildStage, CompileError> {
        Elaborator::new(&self.program, &const_mir.program, &map_ir.program)
            .build_raw_module(canonical_path)
            .map(|design| self.build_stage(design))
    }
}
