//! Exercise the emitted modules directly. Icarus evaluates the default
//! parameter expressions and connects the real packed ports.
use super::*;
use std::{fmt::Write, fs, path::Path, process::Command};

pub(super) fn run(dir: &Path, tool: &str, args: &[&str]) -> String {
    let output = Command::new(tool)
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && !text.contains("ERROR:"),
        "{tool} {args:?}\n{}\n{text}",
        String::from_utf8_lossy(&output.stderr),
    );
    text.into_owned()
}

fn emitted() -> String {
    let design = fixture::compile(&[("std.fixed", FIXED)]);
    syl_emit::SystemVerilogBackend::new()
        .emit(design.hwir().unwrap())
        .unwrap()
}

fn literal(width: u32, value: i64) -> String {
    format!(
        "{width}'b{}",
        Value::from_u64(width, value as u64).to_binary()
    )
}

fn arithmetic(
    sv: &mut String,
    prefix: &str,
    signed: bool,
    (aw, af): (u32, u32),
    (bw, bf): (u32, u32),
) {
    let f = af.max(bf);
    let sw = (aw - af).max(bw - bf) + f + 1;
    let pw = aw + bw;
    writeln!(
        sv,
        r#"if (1) begin : {prefix}_pair_{aw}_{af}_{bw}_{bf}
        reg [{aw}-1:0] a;
        reg [{bw}-1:0] b;
        wire [{sw}-1:0] sum;
        wire [{pw}-1:0] product;
        {prefix}FixedAdd #(.AW({aw}), .AF({af}), .BW({bw}), .BF({bf})) adder (.*);
        {prefix}FixedMul #(.AW({aw}), .AF({af}), .BW({bw}), .BF({bf})) multiplier (.*);
        initial begin"#
    )
    .unwrap();
    for a in raw_values(aw, signed) {
        for b in raw_values(bw, signed) {
            let sum = literal(sw, (a << (f - af)) + (b << (f - bf)));
            let product = literal(pw, a * b);
            writeln!(
                sv,
                r#"a={a}; b={b}; #1;
                if (sum !== {sum} || product !== {product})
                    $fatal(1, "%m a={a} b={b} sum=%b product=%b", sum, product);"#
            )
            .unwrap();
        }
    }
    sv.push_str("$display(\"ok\"); end end\n");
}

fn rescale(sv: &mut String, prefix: &str, signed: bool, (w, f): (u32, u32), (ow, of): (u32, u32)) {
    let bounds = raw_values(ow, signed);
    writeln!(
        sv,
        r#"if (1) begin : {prefix}_scale_{w}_{f}_{ow}_{of}
        reg [{w}-1:0] x;
        wire [{ow}-1:0] y00, y01, y10, y11;"#
    )
    .unwrap();
    let policies = [(0, 0), (0, 1), (1, 0), (1, 1)];
    for (even, sat) in policies {
        writeln!(sv, "{prefix}FixedRescale #(.W({w}), .F({f}), .OUT_W({ow}), .OUT_F({of}),
            .ROUND_EVEN(1'b{even}), .SATURATE(1'b{sat})) scale{even}{sat} (.x(x), .y(y{even}{sat}));").unwrap();
    }
    sv.push_str("initial begin\n");
    for raw in raw_values(w, signed) {
        writeln!(sv, "x={raw}; #1;").unwrap();
        for (even, sat) in policies {
            let scaled = quantize(raw << of, 1 << f, even == 1);
            let wanted = if sat == 1 {
                scaled.clamp(bounds.start, bounds.end - 1)
            } else {
                scaled
            };
            let expected = literal(ow, wanted);
            writeln!(
                sv,
                r#"if (y{even}{sat} !== {expected})
                $fatal(1, "%m x={raw} expected {expected}, y{even}{sat}=%b", y{even}{sat});"#
            )
            .unwrap();
        }
    }
    sv.push_str("$display(\"ok\"); end end\n");
}

#[test]
fn emitted_rtl_matches_all_formats_and_input_patterns_through_three_bits() {
    if Command::new("iverilog").arg("-V").output().is_err() {
        return;
    }
    let mut rtl = emitted();
    rtl.push_str("\nmodule tb;\n");
    let mut groups = 0;
    for (prefix, signed) in [("S", true), ("U", false)] {
        let small = || formats(signed).filter(|&(w, _)| w <= 3);
        for a in small() {
            for b in small() {
                arithmetic(&mut rtl, prefix, signed, a, b);
                rescale(&mut rtl, prefix, signed, a, b);
                groups += 2;
            }
        }
    }
    rtl.push_str("endmodule\n");
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("fixed_test.sv"), rtl).unwrap();
    run(
        dir.path(),
        "iverilog",
        &["-g2012", "-s", "tb", "-o", "sim", "fixed_test.sv"],
    );
    let log = run(dir.path(), "vvp", &["sim"]);
    assert_eq!(groups, 234);
    assert_eq!(log.lines().filter(|s| *s == "ok").count(), groups);
}

#[test]
fn mixed_precision_and_one_bit_modules_lint_and_synthesize() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("fixed.sv"), emitted()).unwrap();
    let lint = Command::new("verilator").arg("--version").output().is_ok();
    let synth = Command::new("yosys").arg("-V").output().is_ok();
    for (top, widths) in [
        ("SFixedAdd", [13, 1, 7, 6]),
        ("UFixedAdd", [3, 3, 5, 0]),
        ("SFixedMul", [12, 8, 8, 6]),
        ("UFixedMul", [5, 5, 8, 8]),
        ("SFixedRescale", [22, 14, 12, 8]),
        ("SFixedRescale", [1, 0, 1, 0]),
        ("UFixedRescale", [4, 4, 3, 0]),
    ] {
        let names = if top.ends_with("Rescale") {
            ["W", "F", "OUT_W", "OUT_F"]
        } else {
            ["AW", "AF", "BW", "BF"]
        };
        let mut params = String::new();
        let mut args = Vec::new();
        for (name, width) in names.into_iter().zip(widths) {
            args.push(format!("-G{name}={width}"));
            write!(params, " -set {name} {width}").unwrap();
        }
        if lint {
            let mut flags = vec!["--lint-only", "--sv", "--top-module", top, "fixed.sv"];
            flags.extend(args.iter().map(String::as_str));
            run(dir.path(), "verilator", &flags);
        }
        if synth {
            let commands = format!(
                "read_verilog -sv fixed.sv; chparam {params} {top}; hierarchy -check -top {top}; synth -top {top}; check -assert"
            );
            run(dir.path(), "yosys", &["-Q", "-q", "-p", &commands]);
        }
    }
}
