use std::{fs, process::Command};

#[path = "support/simulation_dir_test.rs"]
mod simulation_dir;
use simulation_dir::{SimulationDir, run, tool_available};

const SOURCE: &str = r#"
interface Flow<T> {
    valid:Bit
    ready:Bit
    payload:T
    view sink { in valid out ready in payload }
    view source { out valid in ready out payload }
    view observe { in valid in ready in payload }
}
cell Pipe<T>(up:in Flow<T>.sink) -> down:Flow<T>.source {
    down.valid := up.valid
    down.payload := up.payload
    up.ready := down.ready
}
cell Hold<T>(clk:in Clock, rst:in Reset, s:in Flow<T>.observe) {
    reg waiting:Bit reset(rst, 0)
    reg last:T reset(rst, zero())
    next waiting := s.valid and not s.ready
    next last := s.payload
    assert(not waiting or s.valid, "lost valid")
    assert(not waiting or (s.payload eq last), "hold {last:#x} -> {s.payload:#x}")
}
cell Sample<T>(clk:in Clock, s:in Flow<T>.observe) {
    log("seen {s.valid} {s.ready} {s.payload:#x}")
}
cell Watch<T>(clk:in Clock, s:in Flow<T>.observe) {
    place Sample<T>(clk:clk,s:s)
}
cell Top(clk:in Clock, rst:in Reset, up:in Flow<UInt<9>>.sink, down:out Flow<UInt<9>>.source, lanes:in [2] Flow<UInt<9>>.sink) {
    let mid = place Pipe<UInt<9>>(up:up)
    place Hold<UInt<9>>(clk:clk,rst:rst,s:mid)
    place Watch<UInt<9>>(clk:clk,s:mid)
    mid.ready := down.ready
    down.valid := mid.valid
    down.payload := mid.payload
    inplace Sample<UInt<9>>(clk:clk,s:up)
    place Sample<UInt<9>>(clk:clk,s:down)
    let probes = for i in 0..2 {
        lanes[i].ready := lanes[i].valid
        inplace Watch<UInt<9>>(clk:clk,s:(lanes[i]))
    }
}
"#;

fn observations(text: &str) -> Vec<&str> {
    // Messages from different instances may arrive in any order on an edge.
    let mut values: Vec<_> = text
        .lines()
        .filter_map(|line| line.split_once("seen ").map(|(_, value)| value))
        .collect();
    values.sort_unstable();
    values
}

#[test]
fn monitoring_forwarded_returned_and_generated_views_reports_the_real_handshake() {
    let work = SimulationDir::new("view_observer");
    let write = |name: &str, data: &str| fs::write(work.0.join(name), data).unwrap();
    write("design.syl", SOURCE);
    write(
        "input.json",
        r#"[
{"drive":{"rst":1,"up_valid":0,"up_payload":0,"down_ready":0,"lanes_payload":131077,"lanes_valid":2},"clocks":["clk"]},
{"drive":{"rst":0,"up_valid":1,"up_payload":291,"down_ready":0},"clocks":["clk"]},
{"drive":{"up_payload":11,"down_ready":1},"clocks":["clk"]}
]
"#,
    );
    let sylc = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
        cmd.current_dir(&work.0);
        cmd
    };
    let native = sylc()
        .args([
            "sim",
            "design.syl",
            "--top",
            "Top",
            "--stimulus",
            "input.json",
        ])
        .output()
        .unwrap();
    assert_eq!(native.status.code(), Some(1), "{native:?}");
    let fault = "hold 0x123 -> 0x00b";
    let errors = String::from_utf8(native.stderr).unwrap();
    assert!(
        errors.contains("cycle 3") && errors.contains(fault),
        "{errors}"
    );
    let stdout = String::from_utf8(native.stdout).unwrap();
    let values = observations(&stdout);
    let mut expected = [
        "0 0 0x000",
        "1 0 0x123",
        "1 1 0x00b",
        "0 0 0x005",
        "1 1 0x100",
    ]
    .repeat(3);
    expected.sort_unstable();
    assert_eq!(values, expected);
    run(
        sylc().args(["emit", "design.syl", "--out", "design.sv"]),
        "emit observer",
    );
    if !tool_available("iverilog") {
        return;
    }
    write(
        "bench.sv",
        r#"module bench;
    bit clk = 0;
    logic rst, up_valid, down_ready;
    logic [8:0] up_payload;
    logic [1:0] lanes_valid;
    logic [17:0] lanes_payload;
    wire up_ready, down_valid;
    wire [8:0] down_payload;
    wire [1:0] lanes_ready;
    Top dut(.*);
    task tick;
        #1;
        if (up_ready !== down_ready || down_valid !== up_valid ||
            down_payload !== up_payload || lanes_ready !== lanes_valid)
            $fatal(1, "observer changed data or control");
        clk = 1; #1; clk = 0; #1;
    endtask
    initial begin
        lanes_valid = 2; lanes_payload = 131077;
        rst = 1; up_valid = 0; up_payload = 0; down_ready = 0; tick;
        rst = 0; up_valid = 1; up_payload = 291; tick;
        up_payload = 11; down_ready = 1; tick;
        $finish;
    end
endmodule
"#,
    );
    run(
        Command::new("iverilog").current_dir(&work.0).args([
            "-g2012",
            "-s",
            "bench",
            "-o",
            "rtl",
            "design.sv",
            "bench.sv",
        ]),
        "Icarus compile",
    );
    let rtl = run(
        Command::new("vvp").current_dir(&work.0).arg("rtl"),
        "Icarus run",
    );
    let text = String::from_utf8(rtl.stdout).unwrap();
    assert_eq!(observations(&text), values);
    assert!(text.contains(fault), "{text}");
}
