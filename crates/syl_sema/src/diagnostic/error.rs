use super::SemanticDiagnosticStage;
use syl_span::{Diagnostic, DiagnosticRelatedInfo, Span};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HirError {
    #[error("duplicate const {name}")]
    DuplicateConst { name: String },
    #[error("duplicate fn {name}")]
    DuplicateFn { name: String },
    #[error("duplicate enum {name}")]
    DuplicateEnum { name: String },
    #[error("duplicate enum variant {name}")]
    DuplicateEnumVariant { name: String },
    #[error("empty enum {name}")]
    EmptyEnum { name: String },
    #[error("duplicate struct {name}")]
    DuplicateStruct { name: String },
    #[error("duplicate bundle {name}")]
    DuplicateBundle { name: String },
    #[error("duplicate interface {name}")]
    DuplicateInterface { name: String },
    #[error("duplicate map {name}")]
    DuplicateMap { name: String },
    #[error("duplicate callable {name}")]
    DuplicateCallable { name: String },
    #[error("unresolved name {name}")]
    UnresolvedName { name: String },
    #[error("internal HIR expression id is missing for expression at {start}..{end}")]
    MissingHirExpr { start: usize, end: usize },
    #[error("internal HIR definition id is missing for {name}")]
    MissingHirDef { name: String },
    #[error("internal HIR local id is missing for {name} at {start}..{end}")]
    MissingHirLocal {
        name: String,
        start: usize,
        end: usize,
    },
    #[error("unknown import {path} at {start}..{end}")]
    UnknownImport {
        path: String,
        start: usize,
        end: usize,
    },
    #[error("ambiguous import {name}; candidates: {candidates}")]
    AmbiguousImport { name: String, candidates: String },
}

impl HirError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::DuplicateConst { .. } => "E_MIDDLE_DUPLICATE_CONST",
            Self::DuplicateFn { .. } => "E_MIDDLE_DUPLICATE_FN",
            Self::DuplicateEnum { .. } => "E_MIDDLE_DUPLICATE_ENUM",
            Self::DuplicateEnumVariant { .. } => "E_MIDDLE_DUPLICATE_ENUM_VARIANT",
            Self::EmptyEnum { .. } => "E_MIDDLE_EMPTY_ENUM",
            Self::DuplicateStruct { .. } => "E_MIDDLE_DUPLICATE_STRUCT",
            Self::DuplicateBundle { .. } => "E_MIDDLE_DUPLICATE_BUNDLE",
            Self::DuplicateInterface { .. } => "E_MIDDLE_DUPLICATE_INTERFACE",
            Self::DuplicateMap { .. } => "E_MIDDLE_DUPLICATE_MAP",
            Self::DuplicateCallable { .. } => "E_MIDDLE_DUPLICATE_CALLABLE",
            Self::UnresolvedName { .. } => "E_MIDDLE_UNRESOLVED_NAME",
            Self::MissingHirExpr { .. } => "E_MIDDLE_MISSING_HIR_EXPR",
            Self::MissingHirDef { .. } => "E_MIDDLE_MISSING_HIR_DEF",
            Self::MissingHirLocal { .. } => "E_MIDDLE_MISSING_HIR_LOCAL",
            Self::UnknownImport { .. } => "E_MIDDLE_UNKNOWN_IMPORT",
            Self::AmbiguousImport { .. } => "E_MIDDLE_AMBIGUOUS_IMPORT",
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TirError {
    #[error("invalid assembly: {reason}")]
    InvalidAssembly { reason: String },
    #[error("compile_error: {message}")]
    CompileTimeFailure { message: String },
    #[error("integer literal {value} out of range for {ty}")]
    LiteralOutOfRange { value: i128, ty: String },
    #[error("integer literal out of range for {ty} ({reason})")]
    WideLiteralOutOfRange { reason: String, ty: String },
    #[error("CDC violation: cannot drive {expected} with {actual} without a reset synchronizer")]
    UnsafeResetDrive { expected: String, actual: String },
    #[error("invalid match: {reason}")]
    InvalidMatch { reason: String },
    #[error("type mismatch: expected {expected}, got {actual}")]
    TypeMismatch { expected: String, actual: String },
    #[error("missing argument {name} for {callable}")]
    MissingArgument { callable: String, name: String },
    #[error("return type mismatch: expected {expected}, got {actual}")]
    ReturnTypeMismatch { expected: String, actual: String },
    #[error("function {name} may finish without returning {expected}")]
    MissingReturnValue { name: String, expected: String },
    #[error("cannot assign to immutable binding {name}")]
    ImmutableAssignment { name: String },
    #[error("hardware statement is not legal in a function")]
    HardwareStatementInFn,
    #[error("cyclic const definition involving {name}")]
    ConstCycle { name: String },
    #[error("recursive struct definition involving {name}")]
    RecursiveStruct { name: String },
    #[error("recursive bundle definition involving {name}")]
    RecursiveBundle { name: String },
    #[error("elaboration if requires bool condition")]
    ElaborationIfRequiresBool,
    #[error("{context} requires nat expression")]
    RequiresNatExpression { context: String },
    #[error("duplicate enum discriminant {value} in {enum_name}")]
    DuplicateEnumDiscriminant { enum_name: String, value: u64 },
    #[error("enum discriminant {variant}={value} does not fit width {width} in {enum_name}")]
    EnumDiscriminantOutOfRange {
        enum_name: String,
        variant: String,
        value: u64,
        width: u64,
    },
    #[error("enum discriminant {variant}={value} is not one-hot in {enum_name}")]
    EnumDiscriminantNotOneHot {
        enum_name: String,
        variant: String,
        value: u64,
    },
    #[error("unknown type {name}")]
    UnknownType { name: String },
    #[error("expression is not valid in elaboration context")]
    InvalidElaborationExpression,
    #[error("bool is a const/proposition type and cannot be used as a hardware value")]
    BoolInHardwareValue,
    #[error("hardware expressions cannot use const/proposition operator {op}")]
    SoftwareOperatorInHardware { op: String },
    #[error("select expression requires a default arm")]
    SelectRequiresDefault,
    #[error("match expression requires at least one arm")]
    MatchRequiresArm,
    #[error("duplicate aggregate field {field} in {ty}")]
    DuplicateAggregateField { ty: String, field: String },
    #[error("aggregate field {field} is missing for {ty}")]
    MissingAggregateField { ty: String, field: String },
    #[error("aggregate field {field} does not exist on {ty}")]
    UnknownAggregateField { ty: String, field: String },
    #[error("duplicate view {view} in interface {interface}")]
    DuplicateView { interface: String, view: String },
    #[error("unknown method {method} for {receiver}")]
    UnknownMethod { receiver: String, method: String },
    #[error("ambiguous method {method} for {receiver}; candidates: {candidates}")]
    AmbiguousMethod {
        receiver: String,
        method: String,
        candidates: String,
    },
    #[error("invalid @fsm declaration ({reason})")]
    InvalidFsm { reason: String },
    #[error("state machine {register} needs an explicit transition for .{state}")]
    FsmMissingTransition { register: String, state: String },
    #[error("state machine {register} requires a named {enumeration} variant for {role}")]
    FsmIllegalState {
        register: String,
        enumeration: String,
        role: String,
    },
    #[error("cannot statically check state machine {register} ({reason})")]
    FsmUnsupportedTransition { register: String, reason: String },
    #[error(
        "state .{state} in {register} is unreachable from reset .{reset} even when guards are ignored"
    )]
    FsmUnreachableState {
        register: String,
        state: String,
        reset: String,
    },
    #[error("invalid @pipeline declaration ({reason})")]
    InvalidPipeline { reason: String },
    #[error(
        "pipeline expects {expected} stages but payload crosses {payload} and valid crosses {valid}"
    )]
    PipelineLatencyMismatch {
        expected: usize,
        payload: usize,
        valid: usize,
    },
    #[error("pipeline flow mismatch ({reason})")]
    PipelineFlowMismatch { reason: String },
    #[error("cannot statically check pipeline ({reason})")]
    PipelineUnsupported { reason: String },
    #[error("invalid CDC synchronizer attribute: {reason}")]
    InvalidCdcSyncAttribute { reason: String },
    #[error("invalid reset qualifier: {detail}")]
    InvalidResetQualifier { detail: String },
}

impl TirError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::CompileTimeFailure { .. } => "E_MIDDLE_COMPILE_ERROR",
            Self::TypeMismatch { .. } => "E_MIDDLE_TYPE_MISMATCH",
            Self::MissingArgument { .. } => "E_MIDDLE_MISSING_ARGUMENT",
            Self::ReturnTypeMismatch { .. } => "E_MIDDLE_RETURN_TYPE_MISMATCH",
            Self::MissingReturnValue { .. } => "E_MIDDLE_MISSING_RETURN",
            Self::ImmutableAssignment { .. } => "E_MIDDLE_IMMUTABLE_ASSIGNMENT",
            Self::HardwareStatementInFn => "E_MIDDLE_HARDWARE_STMT_IN_FN",
            Self::ConstCycle { .. } => "E_MIDDLE_CONST_CYCLE",
            Self::RecursiveStruct { .. } => "E_MIDDLE_RECURSIVE_STRUCT",
            Self::RecursiveBundle { .. } => "E_MIDDLE_RECURSIVE_BUNDLE",
            Self::ElaborationIfRequiresBool => "E_MIDDLE_ELAB_IF_REQUIRES_BOOL",
            Self::RequiresNatExpression { .. } => "E_MIDDLE_REQUIRES_NAT",
            Self::DuplicateEnumDiscriminant { .. } => "E_MIDDLE_DUPLICATE_ENUM_DISCRIMINANT",
            Self::EnumDiscriminantOutOfRange { .. } => "E_MIDDLE_ENUM_DISCRIMINANT_OUT_OF_RANGE",
            Self::EnumDiscriminantNotOneHot { .. } => "E_MIDDLE_ENUM_DISCRIMINANT_NOT_ONEHOT",
            Self::UnknownType { .. } => "E_MIDDLE_UNKNOWN_TYPE",
            Self::InvalidElaborationExpression => "E_MIDDLE_INVALID_ELAB_EXPR",
            Self::BoolInHardwareValue => "E_MIDDLE_BOOL_IN_HARDWARE_VALUE",
            Self::SoftwareOperatorInHardware { .. } => "E_MIDDLE_SOFTWARE_OP_IN_HARDWARE",
            Self::SelectRequiresDefault => "E_MIDDLE_SELECT_REQUIRES_DEFAULT",
            Self::InvalidMatch { .. } => "E_MIDDLE_INVALID_MATCH",
            Self::UnsafeResetDrive { .. } => "E_MIDDLE_CDC_VIOLATION",
            Self::LiteralOutOfRange { .. } | Self::WideLiteralOutOfRange { .. } => {
                "E_MIDDLE_LITERAL_OUT_OF_RANGE"
            }
            Self::MatchRequiresArm => "E_MIDDLE_MATCH_REQUIRES_ARM",
            Self::DuplicateAggregateField { .. } => "E_MIDDLE_DUPLICATE_AGGREGATE_FIELD",
            Self::MissingAggregateField { .. } => "E_MIDDLE_MISSING_AGGREGATE_FIELD",
            Self::UnknownAggregateField { .. } => "E_MIDDLE_UNKNOWN_AGGREGATE_FIELD",
            Self::DuplicateView { .. } => "E_MIDDLE_DUPLICATE_VIEW",
            Self::UnknownMethod { .. } => "E_MIDDLE_UNKNOWN_METHOD",
            Self::AmbiguousMethod { .. } => "E_MIDDLE_AMBIGUOUS_METHOD",
            Self::InvalidFsm { .. } => "E_MIDDLE_INVALID_FSM",
            Self::FsmMissingTransition { .. } => "E_MIDDLE_FSM_MISSING_TRANSITION",
            Self::FsmIllegalState { .. } => "E_MIDDLE_FSM_ILLEGAL_STATE",
            Self::FsmUnsupportedTransition { .. } => "E_MIDDLE_FSM_UNSUPPORTED_TRANSITION",
            Self::FsmUnreachableState { .. } => "E_MIDDLE_FSM_UNREACHABLE_STATE",
            Self::InvalidAssembly { .. } => "E_MIDDLE_INVALID_ASSEMBLY",
            Self::InvalidPipeline { .. } => "E_MIDDLE_INVALID_PIPELINE",
            Self::PipelineLatencyMismatch { .. } => "E_MIDDLE_PIPELINE_LATENCY_MISMATCH",
            Self::PipelineFlowMismatch { .. } => "E_MIDDLE_PIPELINE_FLOW_MISMATCH",
            Self::PipelineUnsupported { .. } => "E_MIDDLE_PIPELINE_UNSUPPORTED",
            Self::InvalidCdcSyncAttribute { .. } => "E_MIDDLE_INVALID_CDC_ATTR",
            Self::InvalidResetQualifier { .. } => "E_MIDDLE_INVALID_RESET_QUALIFIER",
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConstEvalError {
    #[error("{context} is not an elaboration-time expression: {source}")]
    NotElaborationTimeExpression {
        context: String,
        source: Box<LoweringError>,
    },
    #[error("{name} is a hardware value")]
    HardwareValueInConstContext { name: String },
    #[error("unknown elaboration identifier {name}")]
    UnknownElaborationIdentifier { name: String },
    #[error("invalid const unary expression")]
    InvalidConstUnaryExpression,
    #[error("expression is not valid in elaboration context")]
    InvalidElaborationExpression,
    #[error("invalid const binary expression")]
    InvalidConstBinaryExpression,
    #[error("const equality operands have different types")]
    ConstEqualityTypeMismatch,
    #[error("const comparison operands have different types")]
    ConstComparisonTypeMismatch,
    #[error("const logical operands have different types")]
    ConstLogicalTypeMismatch,
    #[error("const arithmetic operands have different types")]
    ConstArithmeticTypeMismatch,
    #[error("const evaluation exceeded sandbox limit of {limit} steps")]
    StepLimitExceeded { limit: usize },
    #[error("constant evaluation requires {required} {resource}, exceeding the limit of {limit}")]
    WordLimitExceeded {
        resource: &'static str,
        required: u64,
        limit: u64,
    },
}

impl ConstEvalError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotElaborationTimeExpression { .. } => "E_MIDDLE_NOT_ELAB_TIME",
            Self::HardwareValueInConstContext { .. } => "E_MIDDLE_HARDWARE_VALUE_IN_CONST",
            Self::UnknownElaborationIdentifier { .. } => "E_MIDDLE_UNKNOWN_ELAB_IDENTIFIER",
            Self::InvalidConstUnaryExpression => "E_MIDDLE_INVALID_CONST_UNARY",
            Self::InvalidElaborationExpression => "E_MIDDLE_INVALID_ELAB_EXPR",
            Self::InvalidConstBinaryExpression => "E_MIDDLE_INVALID_CONST_BINARY",
            Self::ConstEqualityTypeMismatch => "E_MIDDLE_CONST_EQUALITY_TYPE_MISMATCH",
            Self::ConstComparisonTypeMismatch => "E_MIDDLE_CONST_COMPARISON_TYPE_MISMATCH",
            Self::ConstLogicalTypeMismatch => "E_MIDDLE_CONST_LOGICAL_TYPE_MISMATCH",
            Self::ConstArithmeticTypeMismatch => "E_MIDDLE_CONST_ARITH_TYPE_MISMATCH",
            Self::StepLimitExceeded { .. } => "E_MIDDLE_CONST_STEP_LIMIT",
            Self::WordLimitExceeded { .. } => "E_MIDDLE_CONST_WORD_LIMIT",
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CapabilityError {
    #[error("missing connection for input {name} of {callable}")]
    MissingInput { callable: String, name: String },
    #[error("cannot disconnect {name} of {callable}: {reason}")]
    InvalidDisconnect {
        callable: String,
        name: String,
        reason: String,
    },
    #[error("{target} is not drivable in this scope")]
    NotDrivable { target: String },
    #[error("{target} is not readable in this scope")]
    NotReadable { target: String },
    #[error("unresolved name {name}")]
    UnresolvedName { name: String },
    #[error("select guard must be a hardware Bit expression")]
    SelectGuardRequiresBit,
    #[error("expression is not supported by hardware value lowering")]
    UnsupportedHardwareValueExpression,
    #[error("unknown interface {name}")]
    UnknownInterface { name: String },
    #[error("unknown view {name}")]
    UnknownView { name: String },
}

impl CapabilityError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::MissingInput { .. } => "E_MIDDLE_MISSING_INPUT",
            Self::InvalidDisconnect { .. } => "E_MIDDLE_INVALID_DISCONNECT",
            Self::NotDrivable { .. } => "E_MIDDLE_NOT_DRIVABLE",
            Self::NotReadable { .. } => "E_MIDDLE_NOT_READABLE",
            Self::UnresolvedName { .. } => "E_MIDDLE_UNRESOLVED_NAME",
            Self::SelectGuardRequiresBit => "E_MIDDLE_SELECT_GUARD_REQUIRES_BIT",
            Self::UnsupportedHardwareValueExpression => "E_MIDDLE_UNSUPPORTED_HW_VALUE_EXPR",
            Self::UnknownInterface { .. } => "E_MIDDLE_UNKNOWN_INTERFACE",
            Self::UnknownView { .. } => "E_MIDDLE_UNKNOWN_VIEW",
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EirError {
    #[error("cyclic const evaluation involving {name}")]
    ConstCycle { name: String },
    #[error("while/return are not legal in hardware bodies")]
    IllegalHardwareStatement,
    #[error("local const/let/var lowering is not implemented")]
    LocalBindingLoweringUnsupported,
    #[error("signal requires an explicit type in the HWIR lowerer")]
    SignalRequiresType,
    #[error("cannot update outer variable {name} in a for loop with a symbolic range")]
    SymbolicLoopMutation { name: String },
    #[error("reg requires a type")]
    RegisterRequiresType,
    #[error("reg requires one matching Clock port or exactly one Clock port in scope")]
    RegisterRequiresClock,
    #[error("reg reset requires a Reset expression or exactly one Reset port in scope")]
    RegisterRequiresReset,
    #[error("invalid interface type")]
    InvalidInterfaceType,
    #[error("unknown interface {name}")]
    UnknownInterface { name: String },
    #[error("unknown view {name}")]
    UnknownView { name: String },
    #[error("instance callee must be a name")]
    InstanceCalleeMustBeName,
    #[error("unknown parameter {name} for {callable}")]
    UnknownParameter { name: String, callable: String },
    #[error("too many positional arguments for {callable}")]
    TooManyPositionalArguments { callable: String },
    #[error("duplicate argument for parameter {name}")]
    DuplicateArgument { name: String },
    #[error("duplicate connection for port {name}")]
    DuplicateConnection { name: String },
    #[error("map expressions cannot contain assignment")]
    AssignmentInMap,
    #[error("map expressions cannot call hardware generator {name}")]
    HardwareGeneratorCallInMap { name: String },
    #[error("hardware value expressions cannot call generator {name}; use place")]
    HardwareGeneratorCallInExpression { name: String },
    #[error("hardware value expressions cannot call unknown function {name}")]
    UnknownHardwareValueCall { name: String },
    #[error("assert is only supported as a standalone hardware statement")]
    AssertionStatementOnly,
    #[error("log is only supported as a standalone hardware statement")]
    LogStatementOnly,
    #[error("{message}")]
    InvalidFormat { message: String },
    #[error("error is only supported as a standalone hardware statement")]
    RuntimeErrorStatementOnly,
    #[error("assert requires exactly one positional condition argument")]
    AssertionRequiresSingleCondition,
    #[error("error requires exactly one positional message argument")]
    RuntimeErrorRequiresSingleMessage,
    #[error("assert condition must be a hardware Bit expression")]
    AssertionConditionMustBeBit,
    #[error("assert requires a unique Clock or an explicit clk: argument")]
    AssertionRequiresClock,
    #[error("reg {name} cannot be driven directly; use next {name} := ...")]
    ContinuousDriveTargetIsReg { name: String },
    #[error("expression is not supported by hardware value lowering")]
    UnsupportedHardwareValueExpression,
    #[error("aggregate field {field} is missing for {ty}")]
    MissingAggregateField { ty: String, field: String },
    #[error("aggregate field {field} does not exist on {ty}")]
    UnknownAggregateField { ty: String, field: String },
    #[error("expression is not valid in elaboration context")]
    InvalidElaborationExpression,
    #[error("unknown elaboration identifier {name}")]
    UnknownElaborationIdentifier { name: String },
    #[error("inplace requires a cell with a visible body, but {name} is declared extern")]
    InplaceOnExternCell { name: String },
    #[error("CDC synchronizer {name} requires place to preserve its boundary")]
    InplaceOnCdcSyncCell { name: String },
    #[error(
        "reset {reset} domain {reset_domain} does not match clock {clock} domain {clock_domain}"
    )]
    ResetClockDomainMismatch {
        reset: String,
        reset_domain: String,
        clock: String,
        clock_domain: String,
    },
    #[error("reset {name} configuration conflicts: {detail}")]
    ResetConfigConflict { name: String, detail: String },
    #[error("mem requires an array type")]
    MemoryRequiresArrayType,
    #[error("memory operations require a standalone hardware statement")]
    MemoryOpStatementOnly,
    #[error("memory target {name} is not a mem object")]
    MemoryTargetMustBeMem { name: String },
    #[error("mem {name} must be written with mem_write")]
    DirectDriveTargetIsMem { name: String },
}

impl EirError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::ConstCycle { .. } => "E_MIDDLE_CONST_CYCLE",
            Self::IllegalHardwareStatement => "E_MIDDLE_ILLEGAL_HARDWARE_STATEMENT",
            Self::LocalBindingLoweringUnsupported => "E_MIDDLE_LOCAL_BINDING_UNSUPPORTED",
            Self::SignalRequiresType => "E_MIDDLE_SIGNAL_REQUIRES_TYPE",
            Self::SymbolicLoopMutation { .. } => "E_MIDDLE_SYMBOLIC_LOOP_MUTATION",
            Self::RegisterRequiresType => "E_MIDDLE_REGISTER_REQUIRES_TYPE",
            Self::RegisterRequiresClock => "E_MIDDLE_REGISTER_REQUIRES_CLOCK",
            Self::RegisterRequiresReset => "E_MIDDLE_REGISTER_REQUIRES_RESET",
            Self::InvalidInterfaceType => "E_MIDDLE_INVALID_INTERFACE_TYPE",
            Self::UnknownInterface { .. } => "E_MIDDLE_UNKNOWN_INTERFACE",
            Self::UnknownView { .. } => "E_MIDDLE_UNKNOWN_VIEW",
            Self::InstanceCalleeMustBeName => "E_MIDDLE_INSTANCE_CALLEE_MUST_BE_NAME",
            Self::UnknownParameter { .. } => "E_MIDDLE_UNKNOWN_PARAMETER",
            Self::TooManyPositionalArguments { .. } => "E_MIDDLE_TOO_MANY_POSITIONAL_ARGS",
            Self::DuplicateArgument { .. } => "E_MIDDLE_DUPLICATE_ARGUMENT",
            Self::DuplicateConnection { .. } => "E_MIDDLE_DUPLICATE_CONNECTION",
            Self::AssignmentInMap => "E_MIDDLE_ASSIGNMENT_IN_MAP",
            Self::HardwareGeneratorCallInMap { .. } => "E_MIDDLE_HW_GENERATOR_CALL_IN_MAP",
            Self::HardwareGeneratorCallInExpression { .. } => "E_MIDDLE_HW_GENERATOR_CALL_IN_EXPR",
            Self::UnknownHardwareValueCall { .. } => "E_MIDDLE_UNKNOWN_HW_VALUE_CALL",
            Self::LogStatementOnly => "E_MIDDLE_LOG_STATEMENT_ONLY",
            Self::InvalidFormat { .. } => "E_MIDDLE_FORMAT",
            Self::AssertionStatementOnly => "E_MIDDLE_ASSERT_STATEMENT_ONLY",
            Self::RuntimeErrorStatementOnly => "E_MIDDLE_ERROR_STATEMENT_ONLY",
            Self::AssertionRequiresSingleCondition => "E_MIDDLE_ASSERT_REQUIRES_CONDITION",
            Self::RuntimeErrorRequiresSingleMessage => "E_MIDDLE_ERROR_REQUIRES_MESSAGE",
            Self::AssertionConditionMustBeBit => "E_MIDDLE_ASSERT_CONDITION_MUST_BE_BIT",
            Self::AssertionRequiresClock => "E_MIDDLE_ASSERT_REQUIRES_CLOCK",
            Self::ContinuousDriveTargetIsReg { .. } => "E_MIDDLE_CONTINUOUS_DRIVE_TO_REG",
            Self::UnsupportedHardwareValueExpression => "E_MIDDLE_UNSUPPORTED_HW_VALUE_EXPR",
            Self::MissingAggregateField { .. } => "E_MIDDLE_MISSING_AGGREGATE_FIELD",
            Self::UnknownAggregateField { .. } => "E_MIDDLE_UNKNOWN_AGGREGATE_FIELD",
            Self::InvalidElaborationExpression => "E_MIDDLE_INVALID_ELAB_EXPR",
            Self::UnknownElaborationIdentifier { .. } => "E_MIDDLE_UNKNOWN_ELAB_IDENTIFIER",
            Self::InplaceOnExternCell { .. } => "E_MIDDLE_INPLACE_ON_EXTERN_CELL",
            Self::InplaceOnCdcSyncCell { .. } => "E_MIDDLE_INPLACE_ON_CDC_SYNC",
            Self::ResetClockDomainMismatch { .. } => "E_MIDDLE_RESET_DOMAIN_MISMATCH",
            Self::ResetConfigConflict { .. } => "E_MIDDLE_RESET_CONFIG_CONFLICT",
            Self::MemoryRequiresArrayType => "E_MIDDLE_MEMORY_REQUIRES_ARRAY_TYPE",
            Self::MemoryOpStatementOnly => "E_MIDDLE_MEMORY_OP_STATEMENT_ONLY",
            Self::MemoryTargetMustBeMem { .. } => "E_MIDDLE_MEMORY_TARGET_NOT_MEM",
            Self::DirectDriveTargetIsMem { .. } => "E_MIDDLE_DIRECT_DRIVE_TO_MEM",
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DriverError {
    #[error("combinational cycle in {module}: {chain}")]
    CombinationalCycle { module: String, chain: String },
    #[error("CDC violation in @cdc_sync({src}, {dst}, {clock}): {reason}")]
    InvalidSynchronizer {
        src: String,
        dst: String,
        clock: String,
        reason: String,
    },
    #[error("unknown hardware object {name} in module {module}")]
    UnknownHardwareObject { module: String, name: String },
    #[error("next target {name} is not a reg")]
    NextTargetIsNotReg { name: String },
    #[error("continuous drive target {name} is a reg; use next {name} := ...")]
    ContinuousDriveTargetIsReg { name: String },
    #[error("duplicate next driver for {name}")]
    DuplicateNextDriver { name: String },
    #[error("duplicate hardware driver for {name}")]
    DuplicateHardwareDriver { name: String },
    #[error("out {name} is not driven")]
    UndrivenOut { name: String },
    #[error("{place} is outside the bounds of {root}")]
    DriverPlaceOutOfBounds { place: String, root: String },
    #[error("cannot prove {place} is within {root} ({reason})")]
    BoundsUnresolved {
        place: String,
        root: String,
        reason: String,
    },
    #[error(
        "inout port {port} requires a static connection. Use a constant index or separate the input, output and drive enable"
    )]
    DynamicInoutConnection { port: String },
    #[error(
        "dynamic drive of {name} hides a tri-state enable. Select z() directly on the pin and pass the data and enable separately"
    )]
    HiddenInoutEnable { name: String },
    #[error(
        "dynamic drive of {name} needs {lanes} selectable lanes (limit {limit}). Select a smaller subarray"
    )]
    InoutDecodeLimit {
        name: String,
        lanes: u64,
        limit: u64,
    },
    #[error("{name} is read before it is fully driven")]
    UndrivenRead { name: String },
    #[error("signal {name} is not driven")]
    UndrivenSignal { name: String },
    #[error("cell boundary {callable} instance {instance} has no available summary ({status})")]
    MissingCellSummary {
        callable: String,
        instance: String,
        status: String,
    },
    #[error("expression is not supported by hardware value lowering")]
    UnsupportedHardwareValueExpression,
    #[error("unknown parameter {name} for {callable}")]
    UnknownParameter { name: String, callable: String },
    #[error(
        "CDC violation: {signal} launched in {source_domain} sampled by {target} in {target_domain}"
    )]
    CdcViolation {
        source_domain: String,
        target_domain: String,
        signal: String,
        target: String,
    },
    #[error("duplicate memory write port for {name}")]
    DuplicateMemoryWritePort { name: String },
}

impl DriverError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnknownHardwareObject { .. } => "E_MIDDLE_UNKNOWN_HW_OBJECT",
            Self::NextTargetIsNotReg { .. } => "E_MIDDLE_NEXT_TARGET_NOT_REG",
            Self::ContinuousDriveTargetIsReg { .. } => "E_MIDDLE_CONTINUOUS_DRIVE_TO_REG",
            Self::DuplicateNextDriver { .. } => "E_MIDDLE_DUPLICATE_NEXT_DRIVER",
            Self::DuplicateHardwareDriver { .. } => "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER",
            Self::UndrivenOut { .. } => "E_MIDDLE_UNDRIVEN_OUT",
            Self::DriverPlaceOutOfBounds { .. } => "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS",
            Self::BoundsUnresolved { .. } => "E_MIDDLE_BOUNDS_UNRESOLVED",
            Self::DynamicInoutConnection { .. } => "E_MIDDLE_DYNAMIC_INOUT_CONNECTION",
            Self::HiddenInoutEnable { .. } => "E_MIDDLE_HIDDEN_INOUT_ENABLE",
            Self::InoutDecodeLimit { .. } => "E_MIDDLE_INOUT_DECODE_LIMIT",
            Self::UndrivenRead { .. } => "E_MIDDLE_UNDRIVEN_READ",
            Self::UndrivenSignal { .. } => "E_MIDDLE_UNDRIVEN_SIGNAL",
            Self::MissingCellSummary { .. } => "E_MIDDLE_MISSING_CELL_SUMMARY",
            Self::UnsupportedHardwareValueExpression => "E_MIDDLE_UNSUPPORTED_HW_VALUE_EXPR",
            Self::UnknownParameter { .. } => "E_MIDDLE_UNKNOWN_PARAMETER",
            Self::CdcViolation { .. } => "E_MIDDLE_CDC_VIOLATION",
            Self::CombinationalCycle { .. } => "E_MIDDLE_COMBINATIONAL_CYCLE",
            Self::InvalidSynchronizer { .. } => "E_MIDDLE_CDC_VIOLATION",
            Self::DuplicateMemoryWritePort { .. } => "E_MIDDLE_DUPLICATE_MEM_WRITE_PORT",
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HwirError {
    #[error("expression is not supported by hardware value lowering")]
    UnsupportedHardwareValueExpression,
}

impl HwirError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnsupportedHardwareValueExpression => "E_MIDDLE_UNSUPPORTED_HW_VALUE_EXPR",
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoweringError {
    #[error("{0}")]
    Hir(#[from] HirError),
    #[error("{0}")]
    Tir(#[from] TirError),
    #[error("{0}")]
    Const(#[from] ConstEvalError),
    #[error("{0}")]
    Capability(#[from] CapabilityError),
    #[error("{0}")]
    Eir(#[from] EirError),
    #[error("{0}")]
    Driver(#[from] DriverError),
    #[error("{0}")]
    Hwir(#[from] HwirError),
}

impl LoweringError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Hir(error) => error.code(),
            Self::Tir(error) => error.code(),
            Self::Const(error) => error.code(),
            Self::Capability(error) => error.code(),
            Self::Eir(error) => error.code(),
            Self::Driver(error) => error.code(),
            Self::Hwir(error) => error.code(),
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CompileError {
    #[error("{kind}")]
    Lowering {
        kind: Box<LoweringError>,
        diagnostic: Box<Diagnostic>,
    },
}

impl CompileError {
    pub fn kind(&self) -> &LoweringError {
        match self {
            Self::Lowering { kind, .. } => kind.as_ref(),
        }
    }

    pub fn diagnostic(&self) -> &Diagnostic {
        match self {
            Self::Lowering { diagnostic, .. } => diagnostic,
        }
    }

    pub fn to_diagnostic(&self) -> Diagnostic {
        Diagnostic::from(self)
    }

    pub fn lowering_at(kind: impl Into<LoweringError>, span: Span) -> Self {
        Self::lowering_with_related(kind, span, [])
    }

    pub fn lowering_with_related(
        kind: impl Into<LoweringError>,
        span: Span,
        related: impl IntoIterator<Item = (Span, String)>,
    ) -> Self {
        Self::at_stage(
            SemanticDiagnosticStage::Lowering,
            kind.into(),
            span,
            related,
        )
    }

    pub fn driver_error(kind: impl Into<LoweringError>, span: Span) -> Self {
        Self::driver_error_with_related(kind, span, [])
    }

    pub fn driver_error_with_related(
        kind: impl Into<LoweringError>,
        span: Span,
        related: impl IntoIterator<Item = (Span, String)>,
    ) -> Self {
        Self::at_stage(SemanticDiagnosticStage::Driver, kind.into(), span, related)
    }

    fn at_stage(
        stage: SemanticDiagnosticStage,
        kind: LoweringError,
        span: Span,
        related: impl IntoIterator<Item = (Span, String)>,
    ) -> Self {
        let stage: &'static str = stage.into();
        let mut diagnostic = Diagnostic::new(span, kind.to_string())
            .with_code(kind.code())
            .with_source(format!("syl_sema::{stage}"));
        for (span, message) in related {
            diagnostic = diagnostic.with_related(DiagnosticRelatedInfo::new(span, message));
        }
        Self::Lowering {
            kind: Box::new(kind),
            diagnostic: Box::new(diagnostic),
        }
    }
}

impl From<&CompileError> for Diagnostic {
    fn from(value: &CompileError) -> Self {
        match value {
            CompileError::Lowering { diagnostic, .. } => diagnostic.as_ref().clone(),
        }
    }
}

impl From<CompileError> for Diagnostic {
    fn from(value: CompileError) -> Self {
        Diagnostic::from(&value)
    }
}
