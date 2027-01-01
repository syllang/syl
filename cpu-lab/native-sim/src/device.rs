//! Only physical transactions exposed by SystemCore. An access may be probed
//! repeatedly, with side effects confined to the final successful store.
use crate::Result;
use std::{fs, path::Path};

pub const BASE: u64 = 0x8000_0000;
pub const SIZE: usize = 64 << 20;
const MTIMECMP: u64 = 0x0200_4000;
const MTIME: u64 = 0x0200_bff8;
const TX: u64 = 0x1000_0000;
const STATUS: u64 = 0x1000_0005;
const SHUTDOWN: u64 = 0x10_0000;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Access {
    pub addr: u64,
    pub bytes: usize,
    pub store: bool,
    // Canonical zero for loads. Ignore wdata changes during loads.
    pub data: u64,
}

impl Access {
    #[inline(always)]
    pub fn dram(self) -> bool {
        matches!(self.bytes, 1 | 2 | 4 | 8)
            && self.addr.wrapping_sub(BASE) <= (SIZE - self.bytes) as u64
    }
}

pub struct Board {
    ram: Vec<u8>,
    bytewise: bool,
    pub compare: u64,
    pub shutdown: Option<u32>,
    pub uart: Vec<u8>,
}

impl Board {
    pub fn load(dir: &Path, bytewise: bool) -> Result<Self> {
        let mut ram = vec![0; SIZE];
        for (name, start, end) in [
            ("firmware.bin", 0, 2 << 20),
            ("Image", 2 << 20, 30 << 20),
            ("board.dtb", 30 << 20, 32 << 20),
            ("rootfs.cpio", 32 << 20, SIZE),
        ] {
            let path = dir.join(name);
            let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            if bytes.is_empty() || bytes.len() > end - start {
                return Err(format!("invalid length {} for {name}", bytes.len()).into());
            }
            ram[start..start + bytes.len()].copy_from_slice(&bytes);
        }
        Ok(Self {
            ram,
            bytewise,
            compare: u64::MAX,
            shutdown: None,
            uart: Vec::with_capacity(1024),
        })
    }

    pub fn ram_mut(&mut self) -> &mut [u8] {
        &mut self.ram
    }

    /// Return (rdata, mem_error). In particular, a write to mtimecmp
    /// responds with its old value, affecting subsequent idle cycles.
    #[inline(always)]
    pub fn respond(&self, a: Access, ticks: u64) -> (u64, bool) {
        if !matches!(a.bytes, 1 | 2 | 4 | 8) || a.addr & (a.bytes as u64 - 1) != 0 {
            return (0, true);
        }
        if !a.dram() {
            return self.mmio(a, ticks);
        }
        if a.store {
            return (0, false);
        }
        let i = (a.addr - BASE) as usize;
        let value = if self.bytewise {
            let mut value = 0;
            for n in 0..a.bytes {
                value |= u64::from(self.ram[i + n]) << (8 * n);
            }
            value
        } else {
            debug_assert!(self.ram.len() == SIZE);
            debug_assert!(i + a.bytes <= self.ram.len());
            match a.bytes {
                // SAFETY: `self.ram` has length `SIZE`, `a.dram()` proved
                // `i + a.bytes <= SIZE` for `a.bytes` in `1 | 2 | 4 | 8`, and
                // `[u8; N]` has alignment 1.
                1 => u64::from(unsafe { *self.ram.as_ptr().add(i) }),
                2 => u64::from(u16::from_le_bytes(unsafe {
                    *self.ram.as_ptr().add(i).cast::<[u8; 2]>()
                })),
                4 => u64::from(u32::from_le_bytes(unsafe {
                    *self.ram.as_ptr().add(i).cast::<[u8; 4]>()
                })),
                8 => u64::from_le_bytes(unsafe { *self.ram.as_ptr().add(i).cast::<[u8; 8]>() }),
                _ => unreachable!(),
            }
        };
        (value, false)
    }

    #[cold]
    fn mmio(&self, a: Access, ticks: u64) -> (u64, bool) {
        match (a.addr, a.bytes, a.store) {
            (MTIMECMP, 8, _) => (self.compare, false),
            (MTIME, 8, false) => (ticks, false),
            (STATUS, 1, false) => (0x60, false),
            (TX, 1, true) | (SHUTDOWN, 4, true) => (0, false),
            _ => (0, true),
        }
    }

    /// Called once for each acknowledged store after request stability.
    #[inline(always)]
    pub fn commit(&mut self, a: Access) {
        debug_assert!(a.store && !self.respond(a, 0).1);
        assert!(matches!(a.bytes, 1 | 2 | 4 | 8));
        if a.dram() {
            let i = (a.addr - BASE) as usize;
            if self.bytewise {
                for n in 0..a.bytes {
                    self.ram[i + n] = (a.data >> (8 * n)) as u8;
                }
            } else {
                debug_assert!(self.ram.len() == SIZE);
                debug_assert!(i + a.bytes <= self.ram.len());
                match a.bytes {
                    // SAFETY: `self.ram` has length `SIZE`, `a.dram()` proved
                    // `i + a.bytes <= SIZE` for `a.bytes` in `1 | 2 | 4 | 8`, and
                    // `[u8; N]` has alignment 1.
                    1 => unsafe { *self.ram.as_mut_ptr().add(i) = a.data as u8 },
                    2 => unsafe {
                        *self.ram.as_mut_ptr().add(i).cast::<[u8; 2]>() =
                            (a.data as u16).to_le_bytes();
                    },
                    4 => unsafe {
                        *self.ram.as_mut_ptr().add(i).cast::<[u8; 4]>() =
                            (a.data as u32).to_le_bytes();
                    },
                    8 => unsafe {
                        *self.ram.as_mut_ptr().add(i).cast::<[u8; 8]>() = a.data.to_le_bytes();
                    },
                    _ => unreachable!(),
                }
            }
        } else {
            self.commit_mmio(a);
        }
    }

    #[cold]
    fn commit_mmio(&mut self, a: Access) {
        match a.addr {
            MTIMECMP => self.compare = a.data,
            TX => self.uart.push(a.data as u8),
            SHUTDOWN => self.shutdown = Some(a.data as u32),
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
#[path = "device_test.rs"]
mod tests;
