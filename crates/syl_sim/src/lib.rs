#![doc = include_str!("../README.md")]

mod batch_cpu;
pub mod bench;
mod constant;
mod design;
mod fast_cpu;
mod jit_cpu;
pub use jit_cpu::{JitCpuSimulator, JitProgram, JitStepOptions, JitStepper};
#[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
pub use jit_cpu::{AotBatchBindingV1, AotBatchExitV1, AotBatchProgressV1, AotBatchTotalsV1};
pub mod gpu_cuda;
pub mod live;
mod lower;
mod memory;
pub mod runtime;
mod schedule;
pub mod value;
pub mod vcd;

pub use design::{
    AssertId, ClockDomain, CombAssign, CombId, DomainId, GenerateScope, InstanceFamily, InstanceId,
    MemCombReadPort, MemId, MemSyncReadPort, MemWritePort, ParamValue, PhysicalBinding,
    PhysicalBindings, RegId, ResetDomain, ResetId, Selector, SignalId, SimAssert, SimDesign,
    SimError, SimExpr, SimExternInstance, SimInstance, SimLoadError, SimLog, SimMem, SimPort,
    SimReg, SimSignal, SimTarget, SourceLocation, TemplateId,
};
pub use syl_hw::{HwBinaryOp, HwDirection, HwResetMode, HwResetPolarity, HwSelectMode, HwUnaryOp};

pub use batch_cpu::{BatchCpuSimulator, BatchFailure};
pub use fast_cpu::{FastBatchCpuSimulator, FastFamilyProgram, FastProgram, FastTile};
pub use runtime::{
    AssertionFailure, ClockEvent, ExternModel, RuntimeError, Simulator, StateMode,
    UniqueOverlapViolation,
};
pub use value::{Logic, Value};
pub use vcd::VcdWriter;

mod backend;
mod batch_run;
pub use backend::{
    BackendRequest, BackendSelection, CpuSimdMode, GpuKernelMode, LocalBackend, ResolvedBackend,
    SimBackendChoice, select_backend, select_local_backend,
};
pub use batch_run::{
    BatchOptions, BatchResult, FailureCoordinate, SingleTraceResult, batch_stimulus_word,
    replay_failure, run_batch,
};
