//! Test Syl hardware with a local `sylc` process.
//!
//! Start with [`Design::new`] and call [`Design::sim`] for an interactive
//! simulator or [`Design::formal`] for an independent solver run.
//! See the crate README for complete, runnable examples.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod bits;
mod design;
mod error;
pub mod formal;
mod json;
mod sim;

pub use bits::{Bits, IntoBits};
pub use design::Design;
pub use error::{Error, Failure, Result};
pub use sim::{
    Direction, Polarity, Port, RecordingReport, Sample, Session, Signal, Simulator, Step, Warning,
};
