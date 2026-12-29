use super::*;
use serde_json::Value;

const BENCH: &str = r#"
#include "VCounterPair.h"
#include "verilated_vcd_c.h"

int main(int argc, char** argv) {
    Verilated::traceEverOn(true);
    VCounterPair dut;
    VerilatedVcdC wave;
    dut.trace(&wave, 99);
    const bool inject = argc > 1;
    wave.open(inject ? "fault.vcd" : "rtl.vcd");
    int time = 100;
    auto sample = [&]() {
        dut.eval();
        wave.dump(time);
        time += 10;
    };
    for (int i = 0; i < 6; ++i) {
        dut.rst = (i == 0);
        dut.enable_left = i >= 1 && i <= 3;
        dut.enable_right = (i >= 2 && i <= 4) && !(inject && i == 2);
        dut.clear = (i == 5);
        dut.clk = 0;
        sample();
        dut.clk = 1;
        sample();
        dut.clk = 0;
        sample();
    }
    dut.final();
    wave.close();
}
"#;

const STIMULUS: &str = r#"
[
  {"drive":{"rst":1,"enable_left":0,"enable_right":0,"clear":0},"clocks":["clk"]},
  {"drive":{"rst":0,"enable_left":1},"clocks":["clk"]},
  {"drive":{"enable_right":1},"clocks":["clk"]},
  {"clocks":["clk"]},
  {"drive":{"enable_left":0},"clocks":["clk"]},
  {"drive":{"enable_right":0,"clear":1},"clocks":["clk"]}
]
"#;

#[test]
fn native_and_verilator_vcd_match_after_settle_and_report_the_first_fault() {
    if !tool_available("verilator") {
        eprintln!("SKIP trace comparison because Verilator is unavailable");
        return;
    }
    let work = SimulationDir::new("CounterPairVcd");
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/mvp/counter.syl")
        .canonicalize()
        .unwrap();
    fs::write(work.0.join("bench.cpp"), BENCH).unwrap();
    fs::write(work.0.join("stimulus.json"), STIMULUS).unwrap();
    let cli = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sylc"));
        command.current_dir(&work.0);
        command
    };
    run(
        cli().arg("sim").arg(&source).args([
            "--top",
            "CounterPair",
            "--param",
            "W=4",
            "--vcd",
            "native.vcd",
            "--stimulus",
            "stimulus.json",
        ]),
        "native VCD",
    );
    run(
        cli().arg("emit").arg(&source).args([
            "--out",
            "design.sv",
            "--top",
            "CounterPair",
            "--source-map",
            "map.json",
        ]),
        "sylc emit",
    );
    run(
        Command::new("verilator").current_dir(&work.0).args([
            "--cc",
            "--exe",
            "--build",
            "-j",
            "2",
            "--trace",
            "--sv",
            "--top-module",
            "CounterPair",
            "-GW=4",
            "design.sv",
            "bench.cpp",
            "-o",
            "trace-dut",
        ]),
        "Verilator trace build",
    );
    let binary = work.0.join("obj_dir/trace-dut");
    run(Command::new(&binary).current_dir(&work.0), "Verilator VCD");
    run(
        Command::new(&binary).current_dir(&work.0).arg("inject"),
        "fault VCD",
    );
    // The native file starts before reset in four-state mode. Verilator dumps
    // two-state data on a shifted, differently spaced timeline.
    let compare = |other: &str, mapped: bool| {
        let mut command = cli();
        command.arg("trace");
        let signal = if mapped {
            command.arg(&source).args([
                "--top",
                "CounterPair",
                "--param",
                "W=4",
                "--source-map",
                "map.json",
            ]);
            "CounterPair.right.count"
        } else {
            "CounterPair.sum"
        };
        command
            .args([
                "--vcd",
                "native.vcd",
                "--compare",
                other,
                "--compare-scope",
                "TOP",
                "--signal",
                signal,
                "--clock",
                "CounterPair.clk",
                "--json",
                "--diagnostics-format",
                "json",
            ])
            .output()
            .unwrap()
    };
    let matched = compare("rtl.vcd", false);
    assert!(matched.status.success(), "{matched:?}");
    let good: Value = serde_json::from_slice(&matched.stdout).unwrap();
    assert_eq!(good["comparison"]["samples"], "6");
    assert_eq!(good["comparison"]["equal"], true);
    assert!(good["mismatch"].is_null());

    let failed = compare("fault.vcd", false);
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    let bad: Value = serde_json::from_slice(&failed.stdout).unwrap();
    let diff = &bad["mismatch"];
    assert_eq!(diff["path"], "CounterPair.sum");
    assert_eq!(diff["time"], "3");
    assert_eq!(diff["left_tick"], "7");
    assert_eq!(diff["right_tick"], "170");
    assert_eq!(diff["left"], "0011");
    assert_eq!(diff["right"], "0010");
    assert_eq!(diff["context"].as_array().unwrap().len(), 5);
    let diagnostics: Value = serde_json::from_slice(&failed.stderr).unwrap();
    assert_eq!(diagnostics["diagnostics"][0]["code"], "E_TRACE_MISMATCH");

    // Verilator aliases right, right_inst.value and right_inst.count. The
    // logical child path and the generated register still retain their identity.
    let matched = compare("rtl.vcd", true);
    assert!(matched.status.success(), "{matched:?}");
    let good: Value = serde_json::from_slice(&matched.stdout).unwrap();
    assert_eq!(good["vcd"]["provenance"]["status"], "verified");
    assert_eq!(
        good["comparison"]["vcd"]["provenance"]["status"],
        "unverified"
    );
    assert_eq!(good["comparison"]["samples"], "6");
    assert_eq!(good["comparison"]["equal"], true);
    let failed = compare("fault.vcd", true);
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    let bad: Value = serde_json::from_slice(&failed.stdout).unwrap();
    let diff = &bad["mismatch"];
    assert_eq!(diff["path"], "CounterPair.right.count");
    assert_eq!(diff["time"], "3");
    assert_eq!(diff["left"], "0001");
    assert_eq!(diff["right"], "0000");
    let signal = &bad["signals"][0];
    assert_eq!(
        signal["compared"]["vcd_path"],
        "TOP.CounterPair.right_inst.count"
    );
    assert_eq!(signal["rtl"]["path"], "CounterPair.right_inst.count");
    let rtl = fs::read_to_string(work.0.join("design.sv")).unwrap();
    let start = signal["rtl"]["byte_start"].as_u64().unwrap() as usize;
    let end = signal["rtl"]["byte_end"].as_u64().unwrap() as usize;
    assert_eq!(&rtl[start..end], "count");
    let diagnostics: Value = serde_json::from_slice(&failed.stderr).unwrap();
    let location = &diagnostics["diagnostics"][0]["location"];
    assert_eq!(location["uri"], signal["source"]["uri"]);
    assert_eq!(location["byte_start"], signal["source"]["byte_start"]);
    let text = fs::read_to_string(&source).unwrap();
    let start = location["byte_start"].as_u64().unwrap() as usize;
    let end = location["byte_end"].as_u64().unwrap() as usize;
    assert!(text[start..end].contains("reg count"));
}
