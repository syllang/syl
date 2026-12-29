use super::{
    Bench, Workload,
    memory::{Inject, Job, Memory},
};
use syl_sim::Value;

fn offer(dut: &mut Bench, job: Job) {
    let descriptor = Value::concat(&[
        Value::from_u64(32, job.src.into()),
        Value::from_u64(32, job.dst.into()),
        Value::from_u64(32, job.length.into()),
        Value::from_u64(8, job.gain.into()),
        Value::from_u64(8, (job.bias as u8).into()),
    ])
    .unwrap();
    dut.sim.drive_named("job", descriptor).unwrap();
    dut.set(&[("start", 1)]);
}

fn start(dut: &mut Bench, job: Job) {
    offer(dut, job);
    dut.expect(&[("error", 0), ("rejected", 0), ("busy", 0)]);
    dut.step(&[]);
    dut.set(&[("start", 0), ("job", 0)]);
    dut.expect(&[("busy", 1), ("completed", 0), ("fault", 0)]);
}

fn idle(dut: &Bench, count: u32, code: u8, address: u32) {
    dut.expect(&[
        ("busy", 0),
        ("completed", count.into()),
        ("fault", (u64::from(code) << 32) | u64::from(address)),
        ("bus_arvalid", 0),
        ("bus_awvalid", 0),
        ("bus_wvalid", 0),
        ("bus_bready", 0),
        ("bus_rready", 0),
    ]);
}

fn finish(dut: &mut Bench, count: u32, code: u8, address: u32) {
    idle(dut, count, code, address);
    dut.expect(&[
        ("done", (code == 0).into()),
        ("error", (code != 0).into()),
        ("rejected", 0),
    ]);
    dut.step(&[]);
    idle(dut, count, code, address);
    dut.expect(&[("done", 0), ("error", 0), ("rejected", 0)]);
}

// Keep X values out of the binary replay trace. In native four-state
// simulation the padding of a readable source word may be uninitialized.
fn check_unknown_padding(workload: &Workload) {
    for bytes in 1..=3 {
        let mut dut = Bench::new(workload);
        start(&mut dut, Job::copy(0x20, 0x40, bytes));
        dut.step(&[("bus_arready", 1)]);
        dut.expect(&[("bus_rready", 1)]);
        dut.set(&[("bus_arready", 0), ("bus_rvalid", 1), ("bus_rlast", 1)]);
        let bits = bytes * 8;
        let pixel = Value::from_u64(bits, 0xa5_6f_93);
        let word = Value::concat(&[Value::x(32 - bits), pixel.clone()]).unwrap();
        dut.sim.drive_named("bus_rdata", word).unwrap();
        dut.sim.tick("clk").unwrap();
        dut.set(&[("bus_rvalid", 0), ("bus_rlast", 0)]);
        for _ in 0..2 {
            dut.sim.tick("clk").unwrap();
        }
        dut.expect(&[
            ("bus_wvalid", 1),
            ("bus_wlast", 1),
            ("bus_wstrb", (1 << bytes) - 1),
            ("bus_wdata", pixel.as_u64().unwrap()),
        ]);
    }
}

#[test]
fn dma_handles_byte_tails_delayed_responses_errors_and_reset() {
    let workload = Workload::example("dma/engine.syl", "DmaEngine");
    check_unknown_padding(&workload);
    let mut dut = Bench::new(&workload);
    let mut memory = Memory::new(0xfe12_d4a5);
    idle(&dut, 0, 0, 0);

    for (job, code, address) in [
        (Job::copy(0, 4, 0), 1, 0),
        (Job::copy(3, 4, 1), 2, 3),
        (Job::copy(0, 7, 2), 2, 7),
        (Job::copy(0xffff_fffc, 4, 5), 3, 0xffff_fffc),
        (Job::copy(0, 0xffff_fff8, 9), 3, 0xffff_fff8),
        (Job::copy(0, 4, 5), 4, 4),
        (Job::copy(8, 4, 5), 4, 4),
    ] {
        offer(&mut dut, job);
        dut.expect(&[("error", 0), ("busy", 0), ("rejected", 0)]);
        dut.step(&[]);
        dut.set(&[("start", 0)]);
        finish(&mut dut, 0, code, address);
    }
    for job in [
        Job::copy(0x100, 0x200, 1),
        Job::copy(0x10c, 0x204, 2),
        Job::copy(0x100, 0x208, 3),
        Job::copy(0xffff_fffc, 0x20c, 4),
        Job::copy(0x1800, 0xffff_fffc, 3),
        Job::copy(0xffff_ffc0, 0xc000_0000, 64),
        Job {
            gain: 157,
            bias: -81,
            ..Job::copy(0x0fd0, 0x3ff8, 181)
        },
        Job {
            gain: 255,
            bias: 127,
            ..Job::copy(0x3ff8, 0x3ff8, 179)
        },
    ] {
        start(&mut dut, job);
        // A second start, even with invalid data, cannot retarget this job.
        offer(&mut dut, Job::copy(3, 2, 0));
        dut.step(&[]);
        dut.set(&[("start", 0)]);
        dut.expect(&[("rejected", 1), ("error", 0), ("busy", 1)]);
        dut.step(&[]);
        dut.expect(&[("rejected", 0), ("error", 0), ("busy", 1)]);
        memory.run(&mut dut, job, None);
        finish(&mut dut, job.length, 0, 0);
    }

    let job = Job::copy(0x400, 0x800, 145);
    for (inject, code, address) in [
        (
            Inject::Read {
                beat: 0,
                response: 1,
            },
            5,
            0x440,
        ),
        (
            Inject::Read {
                beat: 7,
                response: 2,
            },
            5,
            0x45c,
        ),
        (
            Inject::Read {
                beat: 15,
                response: 3,
            },
            5,
            0x47c,
        ),
        (Inject::EarlyLast, 6, 0x478),
        (Inject::LateLast, 6, 0x47c),
        (Inject::Write(1), 7, 0x840),
        (Inject::Write(2), 7, 0x840),
        (Inject::Write(3), 7, 0x840),
    ] {
        start(&mut dut, job);
        memory.run(&mut dut, job, Some((1, inject)));
        finish(&mut dut, 64, code, address);
    }

    // Synchronous fabric reset after part of a read, then in the middle
    // of a fully blocked write. Neither may leak into the next descriptor.
    for writing in [false, true] {
        start(&mut dut, Job::copy(0x500, 0x900, 8));
        dut.step(&[("bus_arready", 1)]);
        dut.step(&[("bus_arready", 0), ("bus_rvalid", 1), ("bus_rdata", 0x1234)]);
        if writing {
            dut.step(&[("bus_rlast", 1)]);
            dut.step(&[("bus_rvalid", 0), ("bus_rlast", 0)]);
            dut.step(&[]);
            dut.expect(&[("bus_awvalid", 1), ("bus_wvalid", 1)]);
        }
        dut.step(&[("rst", 1), ("bus_rvalid", 0)]);
        dut.set(&[("rst", 0)]);
        idle(&dut, 0, 0, 0);
    }
    let final_job = Job::copy(0x80, 0x900, 5);
    start(&mut dut, final_job);
    memory.run(&mut dut, final_job, None);
    finish(&mut dut, 5, 0, 0);
    eprintln!("DMA memory scoreboard: {} cycles", dut.sim.cycle());
    dut.replay();
}
