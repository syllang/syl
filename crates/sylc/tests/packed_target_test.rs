use std::{fs, process::Command};

#[path = "support/simulation_dir_test.rs"]
mod simulation_dir;
use simulation_dir::{SimulationDir, run, tool_available};

#[test]
fn packed_destinations_remain_writable_on_direct_drives_and_instance_outputs() {
    let work = SimulationDir::new("packed_target");
    let write = |name: &str, data: &str| fs::write(work.0.join(name), data).unwrap();
    write(
        "design.syl",
        r#"
bundle Flag { data:Bit }
bundle Word { hi:UInt<3>, lo:UInt<5> }
cell Copy(x:in UInt<3>, y:out UInt<3>) { y := x }
cell Top(x:in UInt<3>, z:in UInt<5>, b:in Bit, words:out [2] Word, flag:out Flag) {
    words[0].hi := x
    words[0].lo := zero()
    place Copy(x:x,y:words[1].hi)
    words[1].lo := z
    flag.data := b
}
"#,
    );
    write(
        "input.json",
        r#"[{"drive":{"x":5,"z":19,"b":1},"expect":{"words":45984,"flag":1}}]"#,
    );
    let sylc = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
        cmd.current_dir(&work.0);
        cmd
    };
    let native = run(
        sylc().args([
            "sim",
            "design.syl",
            "--top",
            "Top",
            "--stimulus",
            "input.json",
        ]),
        "simulate field destinations",
    );
    let text = String::from_utf8(native.stdout).unwrap();
    assert!(
        text.contains("words=1011001110100000") && text.contains("flag=1"),
        "{text}"
    );
    run(
        sylc().args(["emit", "design.syl", "--out", "design.sv"]),
        "emit field destinations",
    );
    let sv = fs::read_to_string(work.0.join("design.sv")).unwrap();
    assert!(
        sv.contains(".y(words[") && sv.contains("assign flag = b;"),
        "{sv}"
    );
    if !tool_available("iverilog") {
        return;
    }
    write(
        "bench.sv",
        r#"module bench;
        bit [2:0] x;
        bit [4:0] z;
        bit b;
        wire [15:0] words;
        wire flag;
        Top dut(.*);
        initial begin
            x = 5; z = 19; b = 1; #1;
            if (words !== 16'hb3a0 || flag !== 1'b1) $fatal(1, "lost packed driver");
            x = 2; z = 13; b = 0; #1;
            if (words !== 16'h4d40 || flag !== 1'b0) $fatal(1, "wrong packed lane");
            $finish;
        end
    endmodule"#,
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
    run(
        Command::new("vvp").current_dir(&work.0).arg("rtl"),
        "Icarus run",
    );
}
