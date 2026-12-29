use super::*;
use std::path::Path;

fn timer() -> SimulationDir {
    let work = SimulationDir::new("csr-timer");
    let map = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/csr/timer.toml");
    run(
        sylc(&work).arg("csr").arg(map).args(["--out-dir", "."]),
        "generate timer interfaces",
    );
    work
}

#[test]
fn software_constants_match_the_reference_and_compile_in_firmware() {
    let work = timer();
    generate_word(&work, 64, 0xfedc_ba98_7654_3210);
    let reference = fs::read_to_string(work.0.join("TimerCsr.md")).unwrap();
    for entry in [
        "Stored reset value `0x00001230`",
        "| 15:4 | `divider` | RW | `0x0000fff0` | `0x123`",
        "| 9:7 | `events` | W1C | `0x00000380`",
        "in `set_status_events`, out `w1c_status_events`",
        "| 31:0 | `value` | RO | `0xffffffff` | live",
        "Pulse the counter reload input.",
    ] {
        assert!(reference.contains(entry), "missing {entry} in {reference}");
    }

    fs::write(
        work.0.join("firmware_test.rs"),
        include_str!("firmware_test.rs"),
    )
    .unwrap();
    let rust_binary = work
        .0
        .join(format!("firmware_rs{}", std::env::consts::EXE_SUFFIX));
    run(
        Command::new("rustc")
            .current_dir(&work.0)
            .args(["--edition=2024", "-Dwarnings", "firmware_test.rs", "-o"])
            .arg(&rust_binary),
        "compile Rust firmware",
    );
    run(&mut Command::new(rust_binary), "exercise Rust constants");

    #[cfg(unix)]
    {
        fs::write(
            work.0.join("firmware_test.c"),
            include_str!("firmware_test.c"),
        )
        .unwrap();
        run(
            Command::new("cc").current_dir(&work.0).args([
                "-std=c11",
                "-pedantic",
                "-Wall",
                "-Wextra",
                "-Werror",
                "firmware_test.c",
                "-o",
                "firmware_c",
            ]),
            "compile C firmware",
        );
        run(
            &mut Command::new(work.0.join("firmware_c")),
            "exercise C constants",
        );
    }
}

#[test]
fn generated_cell_integrates_as_an_ordinary_syl_bus_target() {
    let work = timer();
    fs::write(
        work.0.join("Peripheral.syl"),
        include_str!("peripheral_test.syl"),
    )
    .unwrap();
    let steps = json!([
        // Even a valid request has no effect during reset.
        {"drive":{"rst":1, "bus_req_valid":1, "bus_rsp_ready":0, "bus_write":1,
                  "bus_addr":0, "bus_wdata":0xffff_ffffu32, "bus_wstrb":15,
                  "busy":0, "events":7, "count":0},
         "clocks":["clk"], "expect":{"bus_req_ready":0, "bus_rsp_valid":0, "enabled":0,
                                     "divider":0x123, "reload":0, "irq":0}},
        {"drive":{"rst":0, "bus_write":0, "events":5},
         "clocks":["clk"], "expect":{"bus_req_ready":0, "bus_rsp_valid":1, "bus_rdata":0x1230, "irq":1}},
        // A held write cannot repeat while the previous response is stalled.
        {"drive":{"bus_write":1, "bus_wdata":0x8000_abf1u32, "bus_wstrb":9, "events":0},
         "clocks":["clk"], "expect":{"bus_req_ready":0, "bus_rdata":0x1230, "enabled":0, "reload":0}},
        {"drive":{"bus_rsp_ready":1}, "clocks":["clk"],
         "expect":{"bus_req_ready":1, "bus_rsp_valid":1, "bus_err":0, "bus_rdata":0,
                   "enabled":1, "divider":0x12f, "reload":1}},
        {"drive":{"bus_rsp_ready":0, "bus_addr":4, "bus_wdata":0x380, "bus_wstrb":1},
         "clocks":["clk"], "expect":{"bus_req_ready":0, "reload":0, "irq":1}},
        // The low strobe clears bit 7. A simultaneous set keeps it asserted.
        {"drive":{"bus_rsp_ready":1, "events":1}, "clocks":["clk"], "expect":{"bus_err":0}},
        {"drive":{"bus_write":0, "busy":1, "events":2}, "clocks":["clk"],
         "expect":{"bus_rdata":0x281, "bus_err":0}},
        // The read sampled old events. Hardware setting bit 8 took effect at the edge.
        {"drive":{"events":0}, "clocks":["clk"], "expect":{"bus_rdata":0x381}},
        {"drive":{"bus_write":1, "bus_wstrb":2}, "clocks":["clk"], "expect":{"irq":1}},
        {"drive":{"bus_write":0}, "clocks":["clk"], "expect":{"bus_rdata":0x81}},
        {"drive":{"bus_write":1, "bus_wstrb":1}, "clocks":["clk"], "expect":{"irq":0}},
        // Live inputs may change during backpressure without changing a captured response.
        {"drive":{"bus_write":0, "bus_addr":8, "count":0xafe0_1234u32}, "clocks":["clk"],
         "expect":{"bus_rdata":0xafe0_1234u32, "bus_err":0}},
        {"drive":{"bus_write":1, "bus_rsp_ready":0, "count":7}, "clocks":["clk"],
         "expect":{"bus_rdata":0xafe0_1234u32, "bus_req_ready":0, "bus_err":0}},
        {"drive":{"bus_rsp_ready":1}, "clocks":["clk"], "expect":{"bus_err":1, "bus_rdata":0}},
        {"drive":{"bus_addr":1, "bus_wdata":0, "bus_wstrb":15, "bus_rsp_ready":0},
         "clocks":["clk"], "expect":{"bus_err":1, "bus_rsp_valid":1, "bus_req_ready":0}},
        {"drive":{"bus_rsp_ready":1}, "clocks":["clk"], "expect":{"bus_err":1, "divider":0x12f}},
        {"drive":{"bus_addr":12, "bus_write":0}, "clocks":["clk"], "expect":{"bus_err":1, "bus_rdata":0}},
        {"drive":{"bus_addr":0, "bus_write":1, "bus_wstrb":2, "bus_wdata":0xa000},
         "clocks":["clk"], "expect":{"bus_err":0, "divider":0xa0f}},
        {"drive":{"bus_wstrb":0, "bus_wdata":0xffff_ffffu32},
         "clocks":["clk"], "expect":{"reload":0, "divider":0xa0f}},
        {"drive":{"bus_write":0}, "clocks":["clk"], "expect":{"bus_rdata":0xa0f1}},
        {"drive":{"rst":1, "bus_rsp_ready":0}, "clocks":["clk"],
         "expect":{"bus_req_ready":0, "bus_rsp_valid":0, "divider":0x123, "enabled":0}},
        {"drive":{"rst":0, "bus_req_valid":0}, "clocks":["clk"],
         "expect":{"bus_req_ready":1, "bus_rsp_valid":0}},
    ]);
    simulate(&work, "Peripheral", steps);
}

#[test]
fn verilator_matches_the_software_word_model_for_every_byte_mask() {
    if !tool_available("verilator") {
        eprintln!("SKIP timer RTL simulation, Verilator is unavailable");
        return;
    }
    let work = timer();
    emit(&work, "TimerCsr");
    fs::write(
        work.0.join("timer_test.cpp"),
        include_str!("timer_test.cpp"),
    )
    .unwrap();
    run(
        Command::new("verilator").current_dir(&work.0).args([
            "--cc",
            "--exe",
            "--build",
            "-j",
            "2",
            "--sv",
            "--top-module",
            "TimerCsr",
            "TimerCsr.sv",
            "timer_test.cpp",
            "-o",
            "timer_sim",
        ]),
        "compile timer RTL",
    );
    let out = run(
        Command::new(work.0.join("obj_dir/timer_sim")).current_dir(&work.0),
        "check timer RTL against the word model",
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        "PASS 4096 cycles and every byte mask"
    );
}
