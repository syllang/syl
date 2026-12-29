#[path = "dma_control_test.rs"]
mod control;
#[path = "dma_engine_test.rs"]
mod engine;
#[path = "dma_memory_test.rs"]
mod memory;
#[path = "dma_pipeline_test.rs"]
mod pipeline;

use super::{HwDirection, Simulator, Workload, drive, record_edge, rtl};

// Generate a trace interactively with the four-state simulator. Replay all
// inputs, checking every output before and after each edge in both RTL tools.
struct Bench<'a> {
    workload: &'a Workload,
    sim: Simulator<'a>,
    rows: String,
}

impl<'a> Bench<'a> {
    fn new(workload: &'a Workload) -> Self {
        let mut sim = Simulator::new(&workload.design);
        for pin in workload.design.top_ports() {
            if pin.direction == HwDirection::In {
                drive(&mut sim, &pin.name, 0);
            }
        }
        let mut bench = Self {
            workload,
            sim,
            rows: String::new(),
        };
        bench.step(&[("rst", 1)]);
        bench.set(&[("rst", 0)]);
        bench
    }

    fn set(&mut self, pins: &[(&str, u64)]) {
        for &(pin, value) in pins {
            drive(&mut self.sim, pin, value);
        }
        self.sim.eval_comb().unwrap();
    }

    fn get(&self, pin: &str) -> u64 {
        self.sim
            .read_named(pin)
            .unwrap()
            .as_u64()
            .unwrap_or_else(|| panic!("cycle {}: {pin} has unknown bits", self.sim.cycle()))
    }

    #[track_caller]
    fn expect(&self, pins: &[(&str, u64)]) {
        for &(pin, value) in pins {
            assert_eq!(self.get(pin), value, "{pin} at cycle {}", self.sim.cycle());
        }
    }

    fn step(&mut self, pins: &[(&str, u64)]) {
        self.set(pins);
        record_edge(&mut self.sim, &mut self.rows);
    }

    fn replay(self) {
        rtl::compare(
            &self.workload.dir,
            &self.workload.backends,
            &self.rows,
            self.sim.cycle() as usize,
        );
    }
}

#[test]
fn lite_bridge_parks_independent_responses_and_handles_zero_latency() {
    let workload = Workload::example("std/axi.syl", "AxiLiteTarget");
    let mut dut = Bench::new(&workload);
    dut.expect(&[("ctrl_awready", 1), ("ctrl_wready", 1), ("ctrl_arready", 1)]);

    // An incomplete write cannot block a read. Even W arriving during a
    // SimpleBus stall must leave the *whole* request unchanged.
    dut.step(&[
        ("ctrl_awvalid", 1),
        ("ctrl_awaddr", 0x84),
        ("ctrl_arvalid", 1),
        ("ctrl_araddr", 0x40),
    ]);
    dut.step(&[
        ("ctrl_awvalid", 0),
        ("ctrl_awaddr", 0),
        ("ctrl_arvalid", 0),
        ("ctrl_araddr", 0),
    ]);
    let read = [
        ("bus_req_valid", 1),
        ("bus_write", 0),
        ("bus_addr", 0x40),
        ("bus_wdata", 0),
        ("bus_wstrb", 0),
        ("bus_rsp_ready", 1),
    ];
    dut.expect(&read);
    dut.step(&[
        ("ctrl_wvalid", 1),
        ("ctrl_wdata", 0xf104_9b25),
        ("ctrl_wstrb", 0xa),
    ]);
    dut.expect(&read);
    dut.step(&[("ctrl_wvalid", 0), ("ctrl_wdata", 0), ("ctrl_wstrb", 0)]);
    dut.expect(&read);
    dut.step(&[("bus_req_ready", 1)]);
    for _ in 0..3 {
        dut.expect(&[
            ("bus_req_valid", 0),
            ("bus_rsp_ready", 1),
            ("ctrl_rvalid", 0),
        ]);
        dut.step(&[]);
    }
    dut.step(&[("bus_rsp_valid", 1), ("bus_rdata", 0xfedc_ba98)]);
    dut.step(&[("bus_rsp_valid", 0), ("bus_rdata", 0)]);
    dut.expect(&[
        ("bus_req_valid", 1),
        ("bus_write", 1),
        ("bus_addr", 0x84),
        ("bus_wdata", 0xf104_9b25),
        ("bus_wstrb", 0xa),
        ("bus_rsp_ready", 1),
    ]);
    // Erroneous write responds on the request edge. Hold both responses,
    // then retire just B while accepting the next write data before AW.
    dut.step(&[("bus_rsp_valid", 1), ("bus_err", 1)]);
    dut.set(&[("bus_rsp_valid", 0), ("bus_err", 0)]);
    for _ in 0..3 {
        dut.expect(&[
            ("ctrl_bvalid", 1),
            ("ctrl_bresp", 2),
            ("ctrl_rvalid", 1),
            ("ctrl_rresp", 0),
            ("ctrl_rdata", 0xfedc_ba98),
            ("ctrl_awready", 0),
            ("ctrl_wready", 0),
            ("ctrl_arready", 0),
            ("bus_req_valid", 0),
            ("bus_rsp_ready", 0),
        ]);
        dut.step(&[]);
    }
    dut.step(&[("ctrl_bready", 1)]);
    dut.expect(&[("ctrl_rvalid", 1), ("ctrl_wready", 1)]);
    dut.step(&[
        ("ctrl_wvalid", 1),
        ("ctrl_wdata", 0x86),
        ("ctrl_wstrb", 1),
        ("ctrl_rready", 1),
    ]);
    dut.expect(&[("ctrl_awready", 1), ("ctrl_wready", 0), ("ctrl_arready", 1)]);
    dut.step(&[
        ("ctrl_wvalid", 0),
        ("ctrl_wdata", 0),
        ("ctrl_wstrb", 0),
        ("ctrl_awvalid", 1),
        ("ctrl_awaddr", 0x28),
        ("ctrl_arvalid", 1),
    ]);
    dut.step(&[("ctrl_awvalid", 0), ("ctrl_arvalid", 0)]);
    dut.expect(&[
        ("bus_req_valid", 1),
        ("bus_write", 1),
        ("bus_addr", 0x28),
        ("bus_wdata", 0x86),
        ("bus_wstrb", 1),
    ]);
    dut.step(&[]);
    dut.expect(&[("bus_req_valid", 0), ("ctrl_bvalid", 0)]);
    dut.step(&[("bus_rsp_valid", 1)]);
    dut.expect(&[("ctrl_bvalid", 1), ("ctrl_bresp", 0)]);
    dut.step(&[("bus_rsp_valid", 0)]);
    dut.expect(&[("ctrl_bvalid", 0), ("bus_req_valid", 1), ("bus_write", 0)]);
    dut.step(&[("bus_rsp_valid", 1), ("bus_err", 1), ("bus_rdata", 0xdead)]);
    dut.expect(&[("ctrl_rvalid", 1), ("ctrl_rresp", 2), ("ctrl_rdata", 0)]);

    // A reset between AW and W must discard the partial request.
    dut.step(&[("bus_rsp_valid", 0), ("ctrl_awvalid", 1)]);
    dut.step(&[("rst", 1), ("ctrl_awvalid", 0)]);
    dut.step(&[("rst", 0), ("ctrl_wvalid", 1)]);
    dut.step(&[("ctrl_wvalid", 0)]);
    dut.expect(&[
        ("ctrl_awready", 1),
        ("ctrl_wready", 0),
        ("bus_req_valid", 0),
    ]);
    dut.replay();
}
