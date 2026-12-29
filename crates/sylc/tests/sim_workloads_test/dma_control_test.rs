use super::super::{
    HwDirection, RuntimeError,
    dma_driver::{self, Descriptor, RegisterIo, State, Status},
    rtl,
    simulation_dir::{SimulationDir, run, tool_available},
};
use super::{
    Bench, Workload,
    memory::{Inject, Job, Memory},
};
use std::{fmt::Write, fs, path::Path, process::Command};

#[test]
fn dma_register_artifacts_match_generator() {
    let dma = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/dma");
    let dir = SimulationDir::new("DmaCsr");
    run(
        Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&dir.0)
            .arg("csr")
            .arg(dma.join("registers.toml"))
            .args(["--out-dir", "generated"]),
        "generate DMA peripheral and software definitions",
    );
    for file in ["DmaCsr.syl", "DmaCsr.rs"] {
        let artifact = Path::new("generated").join(file);
        assert_eq!(
            fs::read_to_string(dma.join(&artifact)).unwrap(),
            fs::read_to_string(dir.0.join(&artifact)).unwrap(),
            "regenerate {file} from examples/dma/registers.toml with sylc csr"
        );
    }
}

// Fill the AW slot while W is absent. A second, stalled AW must remain
// stable. Check that the contract sees a real violation through AxiDma.
fn check_stalled_address(workload: &Workload) {
    let mut dut = Bench::new(workload);
    dut.step(&[("ctrl_awvalid", 1), ("ctrl_awaddr", 0x08)]);
    dut.expect(&[("ctrl_awready", 0)]);
    dut.step(&[("ctrl_awaddr", 0x0c)]);
    dut.set(&[("ctrl_awaddr", 0x10)]);
    let cycle = dut.sim.cycle() + 1;
    let inputs = rtl::pins(&dut.sim, HwDirection::In);
    let before = rtl::pins(&dut.sim, HwDirection::Out);
    let Err(RuntimeError::Assertion(failure)) = dut.sim.tick("clk") else {
        panic!("expected a violation of stalled AW stability")
    };
    let message = "AXI4-Lite AWADDR changed during stall";
    assert_eq!(failure.cycle, cycle);
    assert_eq!(failure.message, message);
    writeln!(dut.rows, "{cycle} {inputs} {before} 0").unwrap();
    rtl::expect_assertion(workload, &dut.rows, cycle, message, "Axi4LiteMasterRules");
}

// Execute the example software with real AXI-Lite accesses. Alternate both
// write-channel orders and hold RREADY/BREADY low after the response arrives.
struct Host<'a> {
    dut: Bench<'a>,
    writes: usize,
}

impl Host<'_> {
    fn response(&mut self, write: bool) -> Result<u32, u32> {
        let (valid, ready, resp) = if write {
            ("ctrl_bvalid", "ctrl_bready", "ctrl_bresp")
        } else {
            ("ctrl_rvalid", "ctrl_rready", "ctrl_rresp")
        };
        for _ in 0..16 {
            if self.dut.get(valid) != 0 {
                break;
            }
            self.dut.step(&[]);
        }
        self.dut.expect(&[(valid, 1)]);
        let code = self.dut.get(resp);
        let value = self.dut.get("ctrl_rdata");
        for _ in 0..3 {
            self.dut.step(&[]);
            self.dut
                .expect(&[(valid, 1), (resp, code), ("ctrl_rdata", value)]);
        }
        self.dut.step(&[(ready, 1)]);
        self.dut.set(&[(ready, 0)]);
        self.dut.expect(&[(valid, 0)]);
        if code == 0 {
            Ok(value as u32)
        } else {
            Err(code as u32)
        }
    }

    fn write_masked(&mut self, offset: u32, value: u32, mask: u8) -> Result<(), u32> {
        let (aw_at, w_at) = [(0, 0), (0, 3), (3, 0)][self.writes % 3];
        self.writes += 1;
        for cycle in 0..=aw_at.max(w_at) {
            let aw = cycle == aw_at;
            let w = cycle == w_at;
            self.dut.expect(&[
                ("ctrl_awready", (cycle <= aw_at).into()),
                ("ctrl_wready", (cycle <= w_at).into()),
                ("ctrl_bvalid", 0),
            ]);
            self.dut.step(&[
                ("ctrl_awvalid", aw.into()),
                ("ctrl_awaddr", if aw { offset.into() } else { 0xff }),
                ("ctrl_wvalid", w.into()),
                ("ctrl_wdata", if w { value.into() } else { 0 }),
                ("ctrl_wstrb", if w { mask.into() } else { 0 }),
            ]);
        }
        self.dut.set(&[("ctrl_awvalid", 0), ("ctrl_wvalid", 0)]);
        self.response(true).map(|_| ())
    }
}

impl RegisterIo for Host<'_> {
    type Error = u32;
    fn read32(&mut self, offset: u32) -> Result<u32, Self::Error> {
        self.dut.expect(&[("ctrl_arready", 1)]);
        self.dut
            .step(&[("ctrl_arvalid", 1), ("ctrl_araddr", offset.into())]);
        self.dut.set(&[("ctrl_arvalid", 0), ("ctrl_araddr", 0xff)]);
        self.response(false)
    }

    fn write32(&mut self, offset: u32, value: u32) -> Result<(), Self::Error> {
        self.write_masked(offset, value, 15)
    }
}

fn descriptor(job: Job) -> Descriptor {
    Descriptor {
        source: job.src,
        destination: job.dst,
        length: job.length,
        gain: job.gain,
        bias: job.bias,
    }
}

fn check_signed_bias(host: &mut Host, memory: &mut Memory) {
    // Use the MMIO bit layout as an independent oracle for the generated
    // software encoder. Memory::run checks every transformed pixel.
    for (bias, word) in [(-128, 0x18080), (-1, 0x1ff80), (0, 0x10080), (127, 0x17f80)] {
        let job = Job {
            bias,
            ..Job::copy(0x400, 0x800, 16)
        };
        assert!(dma_driver::submit(host, descriptor(job), true).unwrap());
        assert_eq!(host.read32(0x14), Ok(word));
        memory.run(&mut host.dut, job, None);
        host.dut.step(&[]);
        host.dut.expect(&[("irq", 1)]);
        assert_eq!(
            dma_driver::status(host).unwrap().state,
            State::Done { bytes: job.length }
        );
    }
    dma_driver::acknowledge(host).unwrap();
}

// The CSR samples the write two edges after the bridge captures AW and W.
// A completion just before, on, or just after that sample must leave the
// original result intact and reject the second command.
fn check_start_race(host: &mut Host, read_fault: bool, terminal_edge: usize) {
    let job = Job::copy(0x100, 0x200, 4);
    assert!(dma_driver::submit(host, descriptor(job), true).unwrap());
    host.dut.expect(&[("bus_arvalid", 1)]);
    host.dut.step(&[("bus_arready", 1)]);
    host.dut.set(&[("bus_arready", 0)]);
    host.dut.expect(&[("bus_rready", 1)]);
    if !read_fault {
        host.dut.step(&[("bus_rvalid", 1), ("bus_rlast", 1)]);
        host.dut.set(&[
            ("bus_rvalid", 0),
            ("bus_rlast", 0),
            ("bus_awready", 1),
            ("bus_wready", 1),
        ]);
        for _ in 0..8 {
            if host.dut.get("bus_bready") != 0 {
                break;
            }
            host.dut.step(&[]);
        }
        host.dut.expect(&[("bus_bready", 1)]);
        host.dut.set(&[("bus_awready", 0), ("bus_wready", 0)]);
    }
    host.dut.expect(&[("ctrl_awready", 1), ("ctrl_wready", 1)]);
    for edge in 0..=4 {
        let terminal = edge == terminal_edge;
        host.dut.step(&[
            ("ctrl_awvalid", (edge == 0).into()),
            ("ctrl_wvalid", (edge == 0).into()),
            ("ctrl_awaddr", 0),
            ("ctrl_wdata", 1),
            ("ctrl_wstrb", 1),
            ("bus_bvalid", (terminal && !read_fault).into()),
            ("bus_rvalid", (terminal && read_fault).into()),
            ("bus_rlast", (terminal && read_fault).into()),
            ("bus_rresp", if terminal && read_fault { 2 } else { 0 }),
        ]);
    }
    host.response(true).unwrap();
    host.dut.expect(&[("bus_arvalid", 0), ("irq", 1)]);
    let state = if read_fault {
        State::Failed {
            bytes: 0,
            code: 5,
            address: job.src,
        }
    } else {
        State::Done { bytes: job.length }
    };
    assert_eq!(
        dma_driver::status(host).unwrap(),
        Status {
            state,
            rejected: true
        }
    );
}

#[test]
fn software_submits_descriptors_and_acknowledges_interrupts() {
    let workload = Workload::example("dma/axi_dma.syl", "AxiDma");
    check_stalled_address(&workload);
    let mut host = Host {
        dut: Bench::new(&workload),
        writes: 0,
    };
    let mut memory = Memory::new(0xb053_c0de);
    let idle = Status {
        state: State::Idle,
        rejected: false,
    };
    assert_eq!(dma_driver::status(&mut host).unwrap(), idle);
    assert_eq!(host.read32(0x14), Ok(128));
    assert_eq!(host.read32(0x20), Err(2)); // Unmapped
    assert_eq!(host.write32(0x18, 1), Err(2)); // Read-only
    assert_eq!(host.write32(0x09, 1), Err(2)); // Misaligned
    host.write_masked(0x08, 0xaabb_ccdd, 0b0101).unwrap();
    assert_eq!(host.read32(0x08), Ok(0x00bb_00dd));
    host.write_masked(0, 1, 0b1110).unwrap();
    assert_eq!(dma_driver::status(&mut host).unwrap(), idle);

    let job = Job {
        gain: 139,
        bias: -23,
        ..Job::copy(0x1ff0, 0x4ff8, 83)
    };
    assert!(dma_driver::submit(&mut host, descriptor(job), true).unwrap());
    assert_eq!(dma_driver::status(&mut host).unwrap().state, State::Busy);
    host.dut.expect(&[
        ("bus_arvalid", 1),
        ("bus_araddr", job.src.into()),
        ("irq", 0),
    ]);
    // Keep AR stalled while changing the *next* job's shadow registers.
    assert!(!dma_driver::submit(&mut host, descriptor(Job::copy(0, 0, 4)), false).unwrap());
    assert_eq!(host.read32(0x08), Ok(job.src));
    host.write32(0x08, 0x100).unwrap();
    host.write32(0x0c, 0x200).unwrap();
    host.write32(0x10, 4).unwrap();
    host.write_masked(0x14, 128, 3).unwrap();
    host.write32(0x00, 1).unwrap(); // Raw doorbell while busy
    assert_eq!(
        dma_driver::status(&mut host).unwrap(),
        Status {
            state: State::Busy,
            rejected: true
        }
    );
    host.write_masked(0x04, 8, 2).unwrap();
    host.dut.expect(&[("irq", 1)]);
    host.write_masked(0x04, 8, 1).unwrap();
    host.dut.expect(&[("irq", 0)]);

    memory.run(&mut host.dut, job, None);
    host.dut.step(&[]);
    host.dut.expect(&[("irq", 1)]);
    assert_eq!(
        dma_driver::status(&mut host).unwrap(),
        Status {
            state: State::Done { bytes: job.length },
            rejected: false
        }
    );
    host.dut.expect(&[("irq", 1)]);
    dma_driver::acknowledge(&mut host).unwrap();
    host.dut.expect(&[("irq", 0)]);
    assert_eq!(dma_driver::status(&mut host).unwrap(), idle);

    let job = Job::copy(0x100, 0x500, 69);
    assert!(dma_driver::submit(&mut host, descriptor(job), false).unwrap());
    memory.run(
        &mut host.dut,
        job,
        Some((
            1,
            Inject::Read {
                beat: 1,
                response: 2,
            },
        )),
    );
    assert_eq!(
        dma_driver::status(&mut host).unwrap().state,
        State::Failed {
            bytes: 64,
            code: 5,
            address: 0x144
        }
    );
    host.dut.expect(&[("irq", 0)]);
    // A new submission clears the old events before restarting.
    let overlap = Job::copy(0x40, 0x44, 8);
    assert!(dma_driver::submit(&mut host, descriptor(overlap), true).unwrap());
    assert_eq!(
        dma_driver::status(&mut host).unwrap().state,
        State::Failed {
            bytes: 0,
            code: 4,
            address: 0x44
        }
    );
    host.dut
        .expect(&[("bus_arvalid", 0), ("bus_awvalid", 0), ("irq", 1)]);
    host.dut.step(&[("rst", 1)]);
    host.dut.set(&[("rst", 0)]);
    host.dut.expect(&[("irq", 0)]);
    assert_eq!(dma_driver::status(&mut host).unwrap(), idle);
    assert_eq!(host.read32(0x14), Ok(128));
    check_signed_bias(&mut host, &mut memory);
    for terminal_edge in 1..=3 {
        check_start_race(&mut host, false, terminal_edge);
        check_start_race(&mut host, true, terminal_edge);
    }
    eprintln!("AXI-Lite software test: {} cycles", host.dut.sim.cycle());
    host.dut.replay();

    if tool_available("yosys") {
        run(
            Command::new("yosys").current_dir(&workload.dir.0).args([
                "-Q",
                "-p",
                "read_verilog -sv design.sv; hierarchy -check -top AxiDma;
                 proc; flatten; opt; select -assert-none t:$dlatch t:$adlatch t:$dlatchsr t:$tribuf;
                 check -assert; synth -top AxiDma; check -assert",
            ]),
            "synthesize AxiDma",
        );
    } else {
        eprintln!("SKIP DMA synthesis: Yosys unavailable");
    }
}
