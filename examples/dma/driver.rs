//! One software owner, with a board-specific implementation of ordered MMIO.
//! Synchronize DMA buffers with the device before submission and with the CPU
//! after completion. Keep the entire final source word readable.

pub mod registers {
    include!("generated/DmaCsr.rs");
}
use registers::*;

/// Each operation waits for the AXI4-Lite response. Offsets are bytes.
pub trait RegisterIo {
    type Error;
    fn read32(&mut self, offset: u32) -> Result<u32, Self::Error>;
    fn write32(&mut self, offset: u32, value: u32) -> Result<(), Self::Error>;
}

#[derive(Debug, Clone, Copy)]
pub struct Descriptor {
    pub source: u32,
    pub destination: u32,
    pub length: u32,
    /// Unsigned Q1.7, with 128 selecting unity.
    pub gain: u8,
    pub bias: i8,
}

#[derive(Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Busy,
    Done { bytes: u32 },
    Failed { bytes: u32, code: u32, address: u32 },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    /// Another start was ignored while the current descriptor was active.
    pub rejected: bool,
}

/// Clear all three sticky events, including their interrupt.
pub fn acknowledge<R: RegisterIo>(io: &mut R) -> Result<(), R::Error> {
    io.write32(SYL_DMACSR_STATUS_OFFSET, SYL_DMACSR_STATUS_W1C_BITS)
}

/// Returns false without modifying any registers if the engine is busy.
/// A submitted descriptor can still fail validation. Check its final status.
pub fn submit<R: RegisterIo>(io: &mut R, job: Descriptor, irq: bool) -> Result<bool, R::Error> {
    if io.read32(SYL_DMACSR_STATUS_OFFSET)? & SYL_DMACSR_STATUS_BUSY_MASK != 0 {
        return Ok(false);
    }
    acknowledge(io)?;
    io.write32(SYL_DMACSR_SOURCE_OFFSET, job.source)?;
    io.write32(SYL_DMACSR_DESTINATION_OFFSET, job.destination)?;
    io.write32(SYL_DMACSR_LENGTH_OFFSET, job.length)?;
    let transform = (u32::from(job.gain) << SYL_DMACSR_TRANSFORM_GAIN_SHIFT)
        | (u32::from(job.bias as u8) << SYL_DMACSR_TRANSFORM_BIAS_SHIFT)
        | (u32::from(irq) << SYL_DMACSR_TRANSFORM_IRQ_ENABLE_SHIFT);
    io.write32(SYL_DMACSR_TRANSFORM_OFFSET, transform)?;
    io.write32(SYL_DMACSR_COMMAND_OFFSET, SYL_DMACSR_COMMAND_START_MASK)?;
    Ok(true)
}

/// Poll without acknowledging. Only successful write responses count toward
/// the byte total. A failed write burst can still have modified memory.
pub fn status<R: RegisterIo>(io: &mut R) -> Result<Status, R::Error> {
    let flags = io.read32(SYL_DMACSR_STATUS_OFFSET)?;
    let state = if flags & SYL_DMACSR_STATUS_BUSY_MASK != 0 {
        State::Busy
    } else if flags & SYL_DMACSR_STATUS_ERROR_MASK != 0 {
        State::Failed {
            bytes: io.read32(SYL_DMACSR_COMPLETED_OFFSET)?,
            code: (flags & SYL_DMACSR_STATUS_CODE_MASK) >> SYL_DMACSR_STATUS_CODE_SHIFT,
            address: io.read32(SYL_DMACSR_FAULT_OFFSET)?,
        }
    } else if flags & SYL_DMACSR_STATUS_DONE_MASK != 0 {
        State::Done {
            bytes: io.read32(SYL_DMACSR_COMPLETED_OFFSET)?,
        }
    } else {
        State::Idle
    };
    Ok(Status {
        state,
        rejected: flags & SYL_DMACSR_STATUS_REJECTED_MASK != 0,
    })
}
