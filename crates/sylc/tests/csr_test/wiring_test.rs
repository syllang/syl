use super::*;

#[test]
fn wiring_is_optional_and_imports_the_unchanged_flat_cell() {
    for (access, reset, absent) in [
        ("ro", "", "Outputs"),
        ("rw", ", reset = -1", "Inputs"),
        ("pulse", "", "Inputs"),
    ] {
        let work = SimulationDir::new("csr-wiring");
        let source = format!(
            r#"schema_version = 1
name = "Only"
address_width = 8
data_width = 8
[[registers]]
name = "channel"
offset = 0
fields = [{{name = "level", access = "{access}", lsb = 7, width = 1, signed = true{reset}}}]
"#
        );
        fs::write(work.0.join("map.toml"), source).unwrap();
        let args = ["csr", "map.toml", "--out-dir"];
        run(sylc(&work).args(args).arg("flat"), "generate flat cell");
        run(
            sylc(&work).args(args).args(["wired", "--wiring"]),
            "generate optional wiring",
        );
        assert_eq!(fs::read_dir(work.0.join("flat")).unwrap().count(), 4);
        assert_eq!(fs::read_dir(work.0.join("wired")).unwrap().count(), 5);
        for file in ["Only.syl", "Only.rs", "Only.h", "Only.md"] {
            assert_eq!(
                fs::read(work.0.join("flat").join(file)).unwrap(),
                fs::read(work.0.join("wired").join(file)).unwrap()
            );
        }
        let file = "wired/OnlyWiring.syl";
        let template = fs::read_to_string(work.0.join(file)).unwrap();
        assert!(!template.contains(&format!("Only{absent}")));
        run(
            sylc(&work).args(["fmt", "--check", file]),
            "check generated wiring format",
        );
        run(
            sylc(&work).args(["check", "--package-root", "wired", file]),
            "check single-direction wiring",
        );
    }
}

#[test]
fn wiring_participates_in_output_preflight_before_any_file_changes() {
    let work = SimulationDir::new("csr-wiring");
    let map = work.0.join("map.toml");
    fs::write(&map, MAP).unwrap();
    fs::hard_link(&map, work.0.join("ExampleWiring.syl")).unwrap();
    let diagnostic = failed(
        sylc(&work)
            .args([
                "csr",
                "map.toml",
                "--out-dir",
                ".",
                "--wiring",
                "--diagnostics-format",
                "json",
            ])
            .output()
            .unwrap(),
    );
    assert_eq!(diagnostic["code"], "E_CLI");
    assert_eq!(fs::read_to_string(map).unwrap(), MAP);
    assert_eq!(fs::read_dir(&work.0).unwrap().count(), 2);
}

#[test]
fn typed_bundles_preserve_byte_enables_sticky_priority_and_bus_timing() {
    let work = SimulationDir::new("csr-wiring");
    fs::write(work.0.join("map.toml"), include_str!("signed_test.toml")).unwrap();
    run(
        sylc(&work).args(["csr", "map.toml", "--wiring", "--out-dir", "."]),
        "generate typed wiring",
    );
    fs::write(
        work.0.join("WiredTrim.syl"),
        include_str!("wired_trim_test.syl"),
    )
    .unwrap();
    let high = 1_u64 << 63;
    let steps = json!([
        {"drive":{"rst":1, "bus_req_valid":1, "bus_rsp_ready":1, "bus_addr":0, "bus_write":1,
                  "bus_wdata":u64::MAX, "bus_wstrb":255, "flag":1, "events":2},
         "clocks":["clk"], "expect":{"bus_req_ready":0, "bus_rsp_valid":0, "delta":0xff00,
                                     "sticky":0xff, "kick":0, "wide":high}},
        // Capture signed status. A later change on the RO input must not disturb a stalled read.
        {"drive":{"rst":0, "bus_write":0, "bus_rsp_ready":0, "events":0},
         "clocks":["clk"], "expect":{"bus_rdata":0x1c08001, "bus_rsp_valid":1, "bus_req_ready":0}},
        {"drive":{"bus_write":1, "bus_wstrb":0x8e, "flag":0},
         "clocks":["clk"], "expect":{"bus_rdata":0x1c08001, "delta":0xff00, "sticky":0xff, "kick":0}},
        // Bit 7 is outside the enabled lanes. The set mask wins over a full W1C clear.
        {"drive":{"bus_rsp_ready":1, "events":2},
         "clocks":["clk"], "expect":{"bus_err":0, "delta":0xfffe, "sticky":2, "kick":0xff800000u32}},
        {"drive":{"bus_write":0, "events":4},
         "clocks":["clk"], "expect":{"bus_rdata":0x80ff00, "sticky":0xfe, "kick":0}},
        {"drive":{"bus_write":1, "bus_wstrb":1, "events":0},
         "clocks":["clk"], "expect":{"delta":0xffff, "sticky":0xfe, "kick":0}},
        {"drive":{"bus_write":0}, "clocks":["clk"], "expect":{"bus_rdata":0x180ff80}},
        {"drive":{"bus_addr":8}, "clocks":["clk"], "expect":{"bus_rdata":high}},
        {"drive":{"bus_write":1, "bus_wstrb":128, "bus_wdata":high - 1},
         "clocks":["clk"], "expect":{"wide":0x7f00000000000000u64}},
        {"drive":{"bus_write":0}, "clocks":["clk"], "expect":{"bus_rdata":0x7f00000000000000u64}},
    ]);
    simulate(&work, "WiredTrim", steps);
    emit(&work, "WiredTrim");
    if tool_available("verilator") {
        run(
            Command::new("verilator").current_dir(&work.0).args([
                "--lint-only",
                "--sv",
                "--top-module",
                "WiredTrim",
                "WiredTrim.sv",
            ]),
            "lint typed wiring and flat cell",
        );
    }
}
