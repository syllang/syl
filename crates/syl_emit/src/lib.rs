mod binding;
pub use binding::bound_parameter_attribute;
mod check;
mod files;
pub use files::{
    EmitOptions, EmittedSvBundle, EmittedSvFile, SourceLocation, SourceLocationLookup,
};
mod inout;
mod lower;
mod sv_ir;
mod symbols;
pub use symbols::{EmittedSvSource, SvModuleMap, SvSymbol, generate_else_label};
mod temporaries;

use std::collections::BTreeMap;
use syl_hw::{HwNormalizer, ParamValue, ParametricHwDesign};
use thiserror::Error;

/// Errors that can occur during SystemVerilog backend compilation.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CompileError {
    #[error(transparent)]
    Top(#[from] syl_hw::HwSelectionError),
    #[error("invalid HWIR for backend consumption: {report}")]
    InvalidHwir { report: syl_hw::HwValidationReport },
    #[error("verilog backend error: {kind}")]
    Verilog { kind: VerilogError },
    #[error("unsupported HWIR for SystemVerilog backend: {message}")]
    UnsupportedHwir { message: String },
}

impl CompileError {
    /// Creates an error for invalid HWIR input.
    pub fn invalid_hwir(report: syl_hw::HwValidationReport) -> Self {
        Self::InvalidHwir { report }
    }

    /// Creates an error for SystemVerilog syntax-level issues.
    pub fn verilog(kind: VerilogError) -> Self {
        Self::Verilog { kind }
    }

    /// Creates an error for HWIR constructs not yet supported by the backend.
    pub fn unsupported_hwir(message: impl Into<String>) -> Self {
        Self::UnsupportedHwir {
            message: message.into(),
        }
    }
}

/// Errors representing malformed or unsupported SystemVerilog during emission.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum VerilogError {
    #[error("module without name at line {line}")]
    ModuleWithoutName { line: usize },
    #[error("endmodule without matching module at line {line}")]
    UnmatchedEndModule { line: usize },
    #[error("endgenerate without matching generate at line {line}")]
    UnmatchedEndGenerate { line: usize },
    #[error("end without matching begin at line {line}")]
    UnmatchedEnd { line: usize },
    #[error("unmatched delimiter {open} opened at line {open_line}")]
    UnmatchedDelimiter { open: char, open_line: usize },
    #[error(
        "mismatched delimiter {open} opened at line {open_line}, closed by {close} at line {line}"
    )]
    MismatchedDelimiter {
        open: char,
        open_line: usize,
        close: char,
        line: usize,
    },
    #[error("module not closed")]
    UnclosedModule,
    #[error("generate block not closed")]
    UnclosedGenerateBlock,
    #[error("begin block not closed")]
    UnclosedBeginBlock,
    #[error("unsupported function call in {module}: {name}")]
    UnsupportedFunctionCall { module: String, name: String },
}

/// SystemVerilog code generation backend — last stage of the compile pipeline.
///
/// Consumes an elaborated [`ParametricHwDesign`], normalizes/validates it, lowers
/// to a backend-local SV IR, then prints synthesizable SystemVerilog text.
///
/// # Main usage flow
///
/// ```text
///  ParametricHwDesign  (from HardwareCompiler / ElaborationOutput)
///              |
///              v
///    +------------------------+
///    | SystemVerilogBackend   |   new()
///    +----------+-------------+
///               |
///     +---------+------------------+
///     |                            |
///     v                            v
///   emit(hwir)                 debug_dump(hwir)
///   Result<String, E>          Result<String, E>
///   (SV source text)           (SV IR structure dump)
///
///  Internally (both paths):
///
///    hwir --> HwNormalizer::normalize
///              |
///              v
///         NormalizedParametricHwDesign
///              |
///              v
///         lower to SvDesign
///              |
///              +--> emit_text + SV validators  (emit only)
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct SystemVerilogBackend {
    parameters: Option<BTreeMap<String, ParamValue>>,
}

impl SystemVerilogBackend {
    pub fn new() -> Self {
        Self { parameters: None }
    }

    /// Fix all parameters on a selected top. Supply effective values including
    /// source defaults. Only the root is fixed, leaving child instances generic.
    ///
    /// Emission rejects an absent top, missing or unknown names and type
    /// mismatches. Resolve defaults and validate dimensions before calling.
    pub fn with_top_parameters(mut self, parameters: BTreeMap<String, ParamValue>) -> Self {
        self.parameters = Some(parameters);
        self
    }

    /// Emits a debug dump of the generated SV module structure.
    pub fn debug_dump(&self, hwir: &ParametricHwDesign) -> Result<String, CompileError> {
        let design = self.compile_sv_design(hwir, None, false, None)?;
        Ok(design.debug_dump())
    }

    /// Compiles the design into a SystemVerilog source string.
    /// Validates both the backend output and the SV syntax.
    pub fn emit(&self, hwir: &ParametricHwDesign) -> Result<String, CompileError> {
        self.emit_with_options(hwir, &EmitOptions::default(), None)
    }

    pub fn emit_with_options(
        &self,
        hwir: &ParametricHwDesign,
        options: &EmitOptions,
        lookup: Option<&dyn SourceLocationLookup>,
    ) -> Result<String, CompileError> {
        let design = self.compile_sv_design(hwir, None, options.source_comments, lookup)?;
        Self::emit_text(&design, options.header_comment, None)
    }

    /// Emit one non-external top and its dependencies, in dependency order.
    /// External instances require separate RTL implementations.
    pub fn emit_top_with_options(
        &self,
        hwir: &ParametricHwDesign,
        top: &str,
        options: &EmitOptions,
        lookup: Option<&dyn SourceLocationLookup>,
    ) -> Result<String, CompileError> {
        let design = self.compile_sv_design(hwir, Some(top), options.source_comments, lookup)?;
        Self::emit_text(&design, options.header_comment, None)
    }

    fn emit_text(
        design: &sv_ir::SvDesign,
        header: bool,
        recorder: Option<&mut symbols::Recorder>,
    ) -> Result<String, CompileError> {
        check::SvBackendValidator::new(design).validate()?;
        let text = sv_ir::printer::text(&design.modules, header, recorder);
        check::SvSourceValidator::new().validate(&text)?;
        Ok(text)
    }

    fn compile_sv_design(
        &self,
        hwir: &ParametricHwDesign,
        top: Option<&str>,
        source_comments: bool,
        lookup: Option<&dyn SourceLocationLookup>,
    ) -> Result<sv_ir::SvDesign, CompileError> {
        let normalized = HwNormalizer::new()
            .normalize(hwir)
            .map_err(CompileError::invalid_hwir)?;
        let emitter = lower::SvEmitter::new(source_comments, lookup);
        match top {
            Some(name) => {
                let selection = normalized.design().select_top(name)?;
                let mut design = emitter.lower(selection.modules().iter().copied())?;
                if let Some(parameters) = &self.parameters {
                    binding::bind(&mut design, hwir, selection.top(), parameters)?;
                }
                Ok(design)
            }
            None if self.parameters.is_some() => Err(CompileError::unsupported_hwir(
                "binding parameters requires a selected top",
            )),
            None => emitter.lower(normalized.modules().iter()),
        }
    }
}

impl Default for SystemVerilogBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
