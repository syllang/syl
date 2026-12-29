use super::{rtl_test::run, *};
use std::{fmt::Write, fs, process::Command};

const FIR: &str = include_str!("../../../../examples/dsp/fir3.syl");
type Sample = (bool, bool, i64, [i64; 3]);

fn samples() -> Vec<Sample> {
    let smooth = [16, 32, 16];
    let half = [32, 0, 0];
    let mut cases = vec![
        (true, true, 2047, [127; 3]),
        (false, true, 256, smooth),
        (false, false, 2047, [127; 3]),
        (false, true, 0, smooth),
        (false, true, 0, smooth),
        (false, true, 0, smooth),
        (false, true, 1, half),
        (false, true, 3, half),
        (false, true, -1, half),
        (false, true, -3, half),
        (false, true, -2048, [-128, 0, 0]),
        (false, true, 2047, [-128, 0, 0]),
        (false, true, 123, smooth),
        (true, false, 0, smooth),
        (false, true, 0, smooth),
    ];
    let mut seed = 0x5eed_1234u32;
    let mut signed = |bits| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        i64::from(seed >> (32 - bits)) - (1i64 << (bits - 1))
    };
    for i in 1..=512 {
        cases.push((
            i % 73 == 0,
            signed(3) >= -2,
            signed(12),
            [signed(8), signed(8), signed(8)],
        ));
    }
    cases.extend([(false, false, 0, smooth); 2]);
    cases
}

#[test]
fn fir_checks_latency_idle_gaps_flushes_and_per_sample_coefficients() {
    let design = fixture::compile(&[("std.fixed", FIXED), ("dsp.fir3", FIR)]);
    let d = SimDesign::lower(&design, "FixedFir3", &Default::default()).unwrap();
    let mut sim = Simulator::new(&d);
    let mut tb = String::from(
        "module tb;
        reg clk, rst, sample_valid;
        reg [11:0] x;
        reg [7:0] c0, c1, c2;
        wire [11:0] y;
        wire result_valid;
        FixedFir3 dut (.*);
        initial begin clk=0;\n",
    );
    let mut history = [0; 2];
    let mut pending = None;
    let mut result = 0;
    let mut clipped = [0; 2];
    for (edge, (rst, valid, x, [a, b, c])) in samples().into_iter().enumerate() {
        for (name, width, raw) in [
            ("rst", 1, i64::from(rst)),
            ("sample_valid", 1, i64::from(valid)),
            ("x", 12, x),
            ("c0", 8, a),
            ("c1", 8, b),
            ("c2", 8, c),
        ] {
            drive(&mut sim, name, width, raw);
            write!(tb, "{name}={raw}; ").unwrap();
        }
        sim.tick("clk").unwrap();
        if rst {
            pending = None;
            result = 0;
            history = [0; 2];
        }
        let result_valid = pending.is_some();
        if let Some(value) = pending.take() {
            result = value;
        }
        if valid && !rst {
            let dot = a * x + b * history[0] + c * history[1];
            let rounded = quantize(dot, 64, true);
            clipped[0] += usize::from(rounded < -2048);
            clipped[1] += usize::from(rounded > 2047);
            pending = Some(rounded.clamp(-2048, 2047));
            history = [x, history[0]];
        }
        let y = Value::from_u64(12, result as u64);
        let flag = u64::from(result_valid);
        assert_eq!(sim.read_named("y").unwrap(), &y, "sample edge {edge}");
        assert_eq!(
            sim.read_named("result_valid").unwrap().as_u64(),
            Some(flag),
            "valid edge {edge}"
        );
        writeln!(
            tb,
            r#"#1 clk=1; #1 clk=0; #1;
            if (result_valid !== 1'b{flag} || y !== 12'b{})
                $fatal(1, "edge {edge}: valid=%b y=%b", result_valid, y);"#,
            y.to_binary()
        )
        .unwrap();
    }
    assert!(clipped.iter().all(|n| *n > 0));
    tb.push_str("$display(\"ok\"); $finish; end endmodule\n");
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let rtl = syl_emit::SystemVerilogBackend::new()
        .emit(design.hwir().unwrap())
        .unwrap();
    fs::write(dir.join("fir3.sv"), rtl).unwrap();
    fs::write(dir.join("fir_test.sv"), tb).unwrap();
    if Command::new("iverilog").arg("-V").output().is_ok() {
        run(
            dir,
            "iverilog",
            &["-g2012", "-s", "tb", "-o", "sim", "fir3.sv", "fir_test.sv"],
        );
        assert!(run(dir, "vvp", &["sim"]).lines().any(|s| s == "ok"));
    }
    if Command::new("verilator").arg("--version").output().is_ok() {
        run(
            dir,
            "verilator",
            &[
                "--lint-only",
                "--sv",
                "--top-module",
                "FixedFir3",
                "fir3.sv",
            ],
        );
    }
    if Command::new("yosys").arg("-V").output().is_ok() {
        for (synth, cell) in [
            (
                "synth_xilinx -family xc7 -flatten -noiopad -noclkbuf",
                "DSP48E1",
            ),
            ("synth_ecp5", "MULT18X18D"),
        ] {
            let cmd = format!(
                "read_verilog -sv fir3.sv; {synth} -top FixedFir3;
                check -assert; select -assert-count 3 t:{cell}"
            );
            run(dir, "yosys", &["-Q", "-q", "-p", &cmd]);
        }
    }
}
