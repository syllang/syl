//! EIR (Elaboration Intermediate Representation) data model.
//!
//! Split by responsibility:
//! - `core` - shared EIR syntax and origin/guard types
//! - `design` - top-level containers
//! - `signal` - signal objects and their behavior
//! - `module` - module structure, ports, parameters, instantiation

pub(crate) mod build;
mod core;
mod design;
pub(crate) mod layout;
mod module;
mod signal;

mod assemble;
mod facts;
mod validate;

pub(crate) use core::{
    EirBinaryOp, EirBound, EirExpansion, EirExpr, EirGuard, EirGuardFrame, EirGuardLabel,
    EirOrigin, EirPlace, EirSelectArm, EirSelectMode, EirUnaryOp, ProjectionWidth,
};
pub(crate) use design::{EirDesign, EirDesignFacts, EirRawDesign};
pub(crate) use module::{
    EirCellExpansion, EirConnection, EirDirection, EirInstance, EirItem, EirModule, EirOutput,
    EirParam, EirParamBind, EirPort, EirPortDomain,
};
pub(crate) use signal::{
    EirDrive, EirDriveInput, EirDriveKind, EirObject, EirObjectInput, EirObjectKind, EirRead,
    EirReset, EirResetMode, EirResetPolarity, EirSignalActivity,
};

pub(crate) use assemble::EirDesignComposer;
pub(crate) use facts::EirFactCollector;
pub(crate) use validate::EirValidator;
