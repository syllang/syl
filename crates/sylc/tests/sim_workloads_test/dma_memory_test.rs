use super::super::advance;
use super::{Bench, pipeline::adjust};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub(super) struct Job {
    pub src: u32,
    pub dst: u32,
    pub length: u32,
    pub gain: u8,
    pub bias: i8,
}

impl Job {
    pub fn copy(src: u32, dst: u32, length: u32) -> Self {
        Self {
            src,
            dst,
            length,
            gain: 128,
            bias: 0,
        }
    }

    fn beats(self) -> u32 {
        self.length.div_ceil(4)
    }

    // Walk word boundaries until the next beat would cross one of the two
    // pages. The hardware instead computes a minimum over byte counts.
    fn burst(self, offset: u32) -> Self {
        let src = self.src + offset;
        let dst = self.dst + offset;
        let remaining = self.length - offset;
        let mut length = remaining.min(4);
        while length < 64 && length < remaining {
            if (src + length).is_multiple_of(4096) || (dst + length).is_multiple_of(4096) {
                break;
            }
            length += (remaining - length).min(4);
        }
        Self {
            src,
            dst,
            length,
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Inject {
    None,
    Read { beat: u32, response: u8 },
    EarlyLast,
    LateLast,
    Write(u8),
}

fn byte(bytes: &BTreeMap<u32, u8>, addr: u32) -> u8 {
    bytes
        .get(&addr)
        .copied()
        .unwrap_or_else(|| (addr.wrapping_mul(0x9e37_79b9) >> 24) as u8)
}

// A sparse, byte-addressed memory slave with a separate end-to-end oracle.
// Never accept a response or data beat just because the DUT advanced time.
pub(super) struct Memory {
    bytes: BTreeMap<u32, u8>,
    seed: u32,
    bursts: usize,
}

impl Memory {
    pub fn new(seed: u32) -> Self {
        Self {
            bytes: BTreeMap::new(),
            seed,
            bursts: 0,
        }
    }

    pub fn run(&mut self, dut: &mut Bench, job: Job, fault: Option<(usize, Inject)>) {
        let mut expected = self.bytes.clone();
        let mut offset = 0;
        for i in 0.. {
            let burst = job.burst(offset);
            let inject = match fault {
                Some((index, injection)) if i == index => injection,
                _ => Inject::None,
            };
            self.read(dut, burst, inject);
            if !matches!(inject, Inject::None | Inject::Write(_)) {
                break;
            }
            // A target may already have committed every word on BRESP error.
            for lane in 0..burst.length {
                let pixel = byte(&self.bytes, burst.src + lane);
                expected.insert(burst.dst + lane, adjust(pixel, job.gain, job.bias));
            }
            self.write(dut, burst, inject);
            self.bursts += 1;
            offset += burst.length;
            if inject != Inject::None || offset == job.length {
                assert!(
                    fault.is_none() || inject != Inject::None,
                    "fault never reached"
                );
                break;
            }
        }
        for address in expected.keys().chain(self.bytes.keys()) {
            assert_eq!(
                self.bytes.get(address),
                expected.get(address),
                "memory mismatch at 0x{address:08x} after {job:?}"
            );
        }
        dut.expect(&[("bus_arvalid", 0), ("bus_awvalid", 0), ("bus_wvalid", 0)]);
    }

    fn read(&mut self, dut: &mut Bench, burst: Job, inject: Inject) {
        let wait = advance(&mut self.seed) % 5 + 1;
        for cycle in 0..=wait {
            dut.expect(&[
                ("bus_arvalid", 1),
                ("bus_araddr", burst.src.into()),
                ("bus_arlen", (burst.beats() - 1).into()),
                ("bus_arsize", 2),
                ("bus_arburst", 1),
                ("bus_arprot", 2),
                ("bus_awvalid", 0),
                ("bus_wvalid", 0),
            ]);
            dut.step(&[("bus_arready", u64::from(cycle == wait))]);
        }
        let beats = match inject {
            Inject::EarlyLast => burst.beats() - 1,
            Inject::LateLast => burst.beats() + 1,
            _ => burst.beats(),
        };
        assert_ne!(beats, 0);
        for i in 0..beats {
            let response = match inject {
                Inject::Read { beat, response } if beat == i => response,
                _ => 0,
            };
            let data = u32::from_le_bytes(std::array::from_fn(|lane| {
                byte(&self.bytes, burst.src.wrapping_add(4 * i + lane as u32))
            }));
            let bubbles = advance(&mut self.seed) % 3;
            for delay in 0..=bubbles {
                dut.expect(&[
                    ("bus_rready", 1),
                    ("bus_arvalid", 0),
                    ("bus_awvalid", 0),
                    ("bus_wvalid", 0),
                ]);
                // Poison invalid cycles so any use before VALID is observable.
                let valid = delay == bubbles;
                dut.step(&[
                    ("bus_rvalid", valid.into()),
                    ("bus_rdata", if valid { data.into() } else { 0xdead_beef }),
                    ("bus_rresp", if valid { response.into() } else { 3 }),
                    ("bus_rlast", u64::from(!valid || i + 1 == beats)),
                ]);
            }
        }
        dut.set(&[
            ("bus_arready", 0),
            ("bus_rvalid", 0),
            ("bus_rlast", 0),
            ("bus_rresp", 0),
        ]);
    }

    fn write(&mut self, dut: &mut Bench, burst: Job, inject: Inject) {
        let mut address = None;
        let mut data = Vec::new();
        let mut held = None;
        let mut tail_stalls = 0;
        let beats = burst.beats() as usize;
        for cycle in 0..256 {
            let random = advance(&mut self.seed);
            let valid = dut.get("bus_wvalid") != 0;
            let last = dut.get("bus_wlast") != 0;
            // Exercise AW first, the entire W burst first, simultaneous AW/W,
            // and independent random stalls. The third mode sustains one W
            // beat per cycle from first to last, with no startup deadline.
            let (aw_ready, mut w_ready) = match self.bursts % 4 {
                0 => (true, cycle >= 6),
                1 => (data.len() == beats, random & 1 != 0),
                2 => (valid, true),
                _ => (random & 1 != 0, random & 2 != 0),
            };
            if self.bursts % 4 != 2 && valid && last && tail_stalls < 3 {
                tail_stalls += 1;
                w_ready = false;
            }
            dut.set(&[
                ("bus_awready", aw_ready.into()),
                ("bus_wready", w_ready.into()),
            ]);
            dut.expect(&[
                ("bus_arvalid", 0),
                ("bus_bready", 0),
                ("bus_awvalid", address.is_none().into()),
                ("bus_wvalid", valid.into()),
                ("bus_wlast", last.into()),
            ]);
            if address.is_none() {
                dut.expect(&[
                    ("bus_awaddr", burst.dst.into()),
                    ("bus_awlen", (burst.beats() - 1).into()),
                    ("bus_awsize", 2),
                    ("bus_awburst", 1),
                    ("bus_awprot", 2),
                ]);
                if aw_ready {
                    address = Some(dut.get("bus_awaddr") as u32);
                }
            }
            let word = dut.get("bus_wdata") as u32;
            let mask = dut.get("bus_wstrb") as u8;
            if let Some(previous) = held {
                assert!(valid, "dropped WVALID under backpressure");
                assert_eq!(previous, (word, mask, last), "changed stalled W payload");
            }
            if self.bursts % 4 == 2 && !data.is_empty() {
                assert!(valid, "bubble in unstalled W burst");
            }
            held = (valid && !w_ready).then_some((word, mask, last));
            if valid {
                let index = data.len();
                assert!(index < beats, "extra write beat");
                assert_eq!(last, index + 1 == beats, "WLAST on beat {index}");
                let lanes = (burst.length - 4 * index as u32).min(4);
                assert_eq!(mask, (1 << lanes) - 1, "WSTRB on beat {index}");
                for byte in &word.to_le_bytes()[lanes as usize..] {
                    assert_eq!(*byte, 0, "inactive WDATA lane on beat {index}");
                }
                if w_ready {
                    data.push((word, mask));
                }
            }
            dut.step(&[]);
            if address.is_some() && data.len() == beats {
                break;
            }
        }
        let base = address.expect("write address timeout");
        assert_eq!(data.len(), beats, "write data timeout");
        for (i, (word, mask)) in data.into_iter().enumerate() {
            for (lane, value) in word.to_le_bytes().into_iter().enumerate() {
                if mask & (1 << lane) != 0 {
                    self.bytes.insert(base + (4 * i + lane) as u32, value);
                }
            }
        }
        dut.set(&[("bus_awready", 0), ("bus_wready", 0)]);
        let response = match inject {
            Inject::Write(value) => value,
            _ => 0,
        };
        let wait = advance(&mut self.seed) % 7;
        for delay in 0..=wait {
            dut.expect(&[
                ("bus_bready", 1),
                ("bus_awvalid", 0),
                ("bus_arvalid", 0),
                ("bus_wvalid", 0),
            ]);
            dut.step(&[
                ("bus_bvalid", u64::from(delay == wait)),
                ("bus_bresp", if delay == wait { response.into() } else { 3 }),
            ]);
        }
        dut.set(&[("bus_bvalid", 0), ("bus_bresp", 0)]);
    }
}
