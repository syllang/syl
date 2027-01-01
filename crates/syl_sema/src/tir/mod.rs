pub mod assembly;
mod binding;
mod bit_ops;
mod builtin;
mod check;
mod checked;
mod checker;
mod consts;
mod design;
pub(crate) use design::{PackedWidthResolver, ScalarDomain};
mod enum_layout;
mod extension_method;
mod phase;
mod return_type;
mod specialization;
#[cfg(test)]
mod type_identity_tests;
mod type_system;

pub use binding::{BindingKind, BindingRef};
pub use builtin::{BuiltinIntrinsic, BuiltinResolver};
pub use checked::{CheckedPipeline, PipelineStage, StateMachine, StateTransition};
pub(crate) use checker::HardwareBlockMode;
pub use checker::TypePhaseChecker;
pub(crate) use design::RemappedTirTables;
pub use design::TirDesign;
pub use phase::Phase;
pub use type_system::{
    TirConstTerm, TirGenericArg, TirResetMode, TirResetPolarity, TirType, TirTypeTable, TypeId,
};
