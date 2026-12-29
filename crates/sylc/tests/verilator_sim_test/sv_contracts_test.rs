use super::*;
use std::{collections::BTreeMap, fmt::Write};
use syl_session::{AnalysisHost, ProjectConfig};
use syl_sim::{ExternModel, SimDesign, Simulator, Value};

mod constants_test;
mod scalar_call_test;
mod wide_constant_test;

/// Use the same Syl source for native elaboration and SV emission.
fn design(work: &SimulationDir, source: &str) -> SimDesign {
    let path = work.0.join("top.syl");
    fs::write(&path, source).unwrap();
    run(
        Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&work.0)
            .args(["emit", "top.syl", "--out", "top.sv"]),
        "sylc emit",
    );
    let mut host = AnalysisHost::with_config(
        ProjectConfig::builder()
            .workspace_roots(vec![work.0.clone()])
            .build(),
    );
    let snapshot = host.load(&[path]).unwrap();
    SimDesign::from_hwir(snapshot.hwir().unwrap(), "Top", &Default::default()).unwrap()
}

fn samples(output: Output) -> Vec<String> {
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_prefix("sample ").map(str::to_owned))
        .collect()
}

fn compare_icarus(work: &SimulationDir, bench: &str, native: &[String]) {
    if tool_available("iverilog") {
        fs::write(work.0.join("tb.sv"), bench).unwrap();
        run(
            Command::new("iverilog")
                .current_dir(&work.0)
                .args(["-g2012", "-s", "tb", "-o", "rtl", "top.sv", "tb.sv"]),
            "Icarus compile",
        );
        let output = run(
            Command::new("vvp").current_dir(&work.0).arg("rtl"),
            "Icarus simulate",
        );
        assert_eq!(samples(output), native);
    }
}

fn implement_pad(work: &SimulationDir, body: &str) {
    let path = work.0.join("top.sv");
    let sv = fs::read_to_string(&path).unwrap();
    assert!(!sv.contains("module Pad ("));
    let echo = if body.contains("echo") {
        ", output [64:0] echo"
    } else {
        ""
    };
    fs::write(
        path,
        format!("{sv}\nmodule Pad(inout [64:0] p{echo}); {body}\nendmodule\n"),
    )
    .unwrap();
}

struct Pad;
impl ExternModel for Pad {
    fn eval(
        &mut self,
        inputs: &BTreeMap<String, Value>,
    ) -> Result<BTreeMap<String, Value>, String> {
        Ok(BTreeMap::from([
            ("p".into(), "1".repeat(65).parse().unwrap()),
            ("echo".into(), inputs["p"].clone()),
        ]))
    }
}

#[test]
fn inout_slices_resolve_actual_formal_and_downstream_reader() {
    for (ty, connection, instance, expected) in [
        (
            "UInt<65>",
            "let e=place Pad(p:p,echo:echo)",
            "e_inst",
            "1".repeat(65),
        ),
        (
            "UInt<65>",
            "let w=place Wrap(p:p,echo:echo)",
            "w_inst.e_inst",
            "1".repeat(65),
        ),
        (
            "[2] UInt<65>",
            "let e=place Pad(p:p[1],echo:echo)",
            "e_inst",
            format!("{}{}", "1".repeat(65), "z".repeat(65)),
        ),
    ] {
        let work = SimulationDir::new("inout");
        let d = design(
            &work,
            &format!(
                "extern cell Pad(p:inout UInt<65>,echo:out UInt<65>)
            cell Wrap(p:inout UInt<65>,echo:out UInt<65>) {{let e=place Pad(p:p,echo:echo)}}
            cell Top(p:inout {ty}, y:out {ty},echo:out UInt<65>) {{ y:=p {connection} }}"
            ),
        );
        let id = d.externs[0].instance;
        let mut s = Simulator::new(&d);
        s.register_extern(id, Pad).unwrap();
        let width = d.signal(s.port("p").unwrap()).width;
        let formal_id = d.instances[id.0].ports[0].signal;
        let mut native = Vec::new();
        for drive in [Value::z(width), Value::zero(width), Value::z(width)] {
            s.drive_named("p", drive.clone()).unwrap();
            s.eval_comb().unwrap();
            let p = s.read_named("p").unwrap();
            let y = s.read_named("y").unwrap();
            let formal = s.read(formal_id);
            let echo = s.read_named("echo").unwrap();
            assert_eq!(y, p);
            assert_eq!(echo, formal);
            if drive == Value::z(width) {
                assert_eq!(p.to_binary(), expected);
                assert_eq!(formal.to_binary(), "1".repeat(65));
            }
            native.push(format!("{p} {y} {formal} {echo}"));
        }
        implement_pad(&work, "assign p = '1; assign echo = p;");
        let bench = format!(
            "module tb; wire [{msb}:0] p,y; reg [{msb}:0] driver; assign p=driver; wire [64:0] echo;
             Top dut(.*); task sample; #1; $display(\"sample %b %b %b %b\",p,y,dut.{instance}.p,echo); endtask
             initial begin driver='z;sample;driver='0;sample;driver='z;sample;end endmodule",
            msb = width-1
        );
        compare_icarus(&work, &bench, &native);
    }
}

#[test]
fn asynchronous_reset_sensitivity_and_branch_match_four_state_sv() {
    for (polarity, active, inactive) in [("ActiveHigh", "1", "0"), ("ActiveLow", "0", "1")] {
        let work = SimulationDir::new(polarity);
        let d = design(
            &work,
            &format!(
                "cell Top(clk:in Clock,rst:in Reset<Async,{polarity}>,i:in Bit)->y:Bit {{
            reg q:Bit reset(rst,0) next q:=i y:=q }}"
            ),
        );
        let mut s = Simulator::new(&d);
        s.drive_named("clk", Value::zero(1)).unwrap();
        let mut native = Vec::new();
        let mut bench =
            String::from("module tb; reg clk,rst,i; wire y; Top dut(.*); initial begin clk=0;\n");
        for (rst, i, y) in [
            (inactive, 1, "x"),
            (active, 1, "0"),
            (inactive, 1, "0"),
            ("x", 1, "1"),
            ("z", 0, "1"),
            (active, 1, "0"),
            (active, 1, "0"),
            (inactive, 1, "0"),
            ("z", 1, "1"),
            ("x", 0, "1"),
            (inactive, 0, "1"),
            ("z", 0, "0"),
        ] {
            s.drive_named("rst", rst.parse().unwrap()).unwrap();
            s.drive_named("i", Value::from_u64(1, i)).unwrap();
            s.eval_comb().unwrap();
            let value = s.read_named("y").unwrap().to_binary();
            assert_eq!(value, y, "{polarity} rst={rst}");
            native.push(value);
            writeln!(bench, "i={i};rst=1'b{rst};#1;$display(\"sample %b\",y);").unwrap();
        }
        bench.push_str("end endmodule");
        compare_icarus(&work, &bench, &native);
    }
}

#[test]
fn decimal_arithmetic_matches_icarus_and_verilator_at_four_widths() {
    let expressions = [
        "(-3)/2",
        "(-7)%3",
        "u/2",
        "u+3",
        "u%3",
        "7/(-3)",
        "7%(-3)",
        "u<<1",
        "2147483648/2",
        "4294967295/2",
        "u/(u+2)",
        "select priority {i=>(-3)/2,default=>0,}",
    ];
    let work = SimulationDir::new("decimal");
    let mut ports = String::from("cell Top(i:in Bit,u:in UInt<8>");
    let mut assignments = String::new();
    let mut bench = String::from("module tb; reg i; reg [7:0] u;\n");
    let mut checks = String::new();
    let mut names = Vec::new();
    for (index, expr) in expressions.iter().enumerate() {
        for width in [8, 32, 65, 130] {
            let name = format!("q{index}_{width}");
            if (expr.contains('u') && width != 8) || (index == 8 || index == 9) && width == 8 {
                continue;
            }
            let ty = if expr.contains('-') { "SInt" } else { "UInt" };
            write!(ports, ",{name}:out {ty}<{width}>").unwrap();
            writeln!(assignments, "{name}:={expr}").unwrap();
            writeln!(bench, "wire [{}:0] {name};", width - 1).unwrap();
            writeln!(checks, "$display(\"sample {name}=%b\",{name});").unwrap();
            names.push(name);
        }
    }
    let d = design(&work, &format!("{ports}){{\n{assignments}}}"));
    let mut s = Simulator::new(&d);
    s.drive_named("i", Value::from_u64(1, 1)).unwrap();
    s.drive_named("u", Value::from_u64(8, 2)).unwrap();
    s.eval_comb().unwrap();
    assert_eq!(s.read_named("q8_32").unwrap().as_u64(), Some(0x4000_0000));
    assert_eq!(s.read_named("q9_32").unwrap().as_u64(), Some(0x7fff_ffff));
    let native: Vec<_> = names
        .iter()
        .map(|n| format!("{n}={}", s.read_named(n).unwrap()))
        .collect();
    write!(
        bench,
        "Top dut(.*);initial begin i=1;u=2;#1;\n{checks}$finish;end endmodule"
    )
    .unwrap();
    compare_icarus(&work, &bench, &native);
    compare_verilator(&work, &bench, &native);
}

fn compare_verilator(work: &SimulationDir, bench: &str, native: &[String]) {
    if tool_available("verilator") {
        fs::write(work.0.join("tb.sv"), bench).unwrap();
        run(
            Command::new("verilator").current_dir(&work.0).args([
                "--binary",
                "--timing",
                "-Wno-fatal",
                "--top-module",
                "tb",
                "top.sv",
                "tb.sv",
            ]),
            "Verilator compile",
        );
        let output = run(
            Command::new(work.0.join("obj_dir/Vtb")).current_dir(&work.0),
            "Verilator simulate",
        );
        assert_eq!(samples(output), native);
    }
}

#[test]
fn large_generic_defaults_and_bindings_match_icarus_and_verilator() {
    for top in [
        "cell Top<N:nat=2147483648,>(i:in Bit)->y:UInt<32> {
            y:=select priority {i=>N/2,default=>0,} }",
        "cell Child<N:nat=2,>(i:in Bit)->y:UInt<32> {y:=select priority {i=>N/2,default=>0,}}
         cell Top(i:in Bit)->y:UInt<32> {let c=place Child<2147483648>(i:i) y:=c}",
        "cell Top<N:nat=2147483648/2,>(i:in Bit)->y:UInt<32> {
            y:=select priority {i=>N,default=>0,} }",
        "cell Top<N:nat=(2147483648+2147483648)/4,>(i:in Bit)->y:UInt<32> {
            y:=select priority {i=>N,default=>0,} }",
        "cell Child<A:nat=8,N:nat=(A+A)/4,>(i:in Bit)->y:UInt<32> {
            y:=select priority {i=>N,default=>0,} }
         cell Top(i:in Bit)->y:UInt<32> {let c=place Child<2147483648>(i:i) y:=c}",
        "const K:nat=2147483648/2
         cell Child<N:nat=2,>(i:in Bit)->y:UInt<32> {y:=select priority {i=>N,default=>0,}}
         cell Top(i:in Bit)->y:UInt<32> {let c=place Child<K>(i:i) y:=c}",
    ] {
        let work = SimulationDir::new("generic");
        let design = design(&work, top);
        let mut sim = Simulator::new(&design);
        sim.drive_named("i", Value::from_u64(1, 1)).unwrap();
        sim.eval_comb().unwrap();
        let y = sim.read_named("y").unwrap();
        assert_eq!(y.as_u64(), Some(0x4000_0000));
        let native = [y.to_binary()];
        let bench = r#"module tb; reg i; wire [31:0] y; Top dut(.*);
            initial begin i=1; #1; $display("sample %b",y); $finish; end endmodule"#;
        compare_icarus(&work, bench, &native);
        compare_verilator(&work, bench, &native);
    }
}

#[test]
fn nat_intermediates_and_final_parameter_width_match_both_sv_tools() {
    let work = SimulationDir::new("nat_width");
    let d = design(
        &work,
        "cell Top<A:nat=4294967295,
        Large:nat=A*A, Log:nat=clog2(A*A), Small:nat=(A+1)/2147483648,>(
        u:in UInt<32>, wide:out UInt<64>, bits:out UInt<8>, mixed:out UInt<32>) {
            wide:=Large
            bits:=Log
            mixed:=u+(4294967293/Small)
        }",
    );
    let mut sim = Simulator::new(&d);
    sim.drive_named("u", Value::zero(8)).unwrap();
    sim.eval_comb().unwrap();
    let native: Vec<_> = [
        ("wide", 0xffff_fffe_0000_0001),
        ("bits", 64),
        ("mixed", 0x7fff_fffe),
    ]
    .into_iter()
    .map(|(name, expected)| {
        let value = sim.read_named(name).unwrap();
        assert_eq!(value.as_u64(), Some(expected), "{name}");
        value.to_binary()
    })
    .collect();
    let bench = r#"module tb; reg [31:0] u; wire [63:0] wide; wire [7:0] bits; wire [31:0] mixed;
        Top dut(.*); initial begin u=0; #1; $display("sample %b", wide);
        $display("sample %b", bits); $display("sample %b", mixed); $finish; end endmodule"#;
    compare_icarus(&work, bench, &native);
    compare_verilator(&work, bench, &native);
}

#[test]
fn inout_ripple_settles_through_all_65_formal_bits_like_icarus() {
    struct Ripple;
    impl ExternModel for Ripple {
        fn eval(
            &mut self,
            inputs: &BTreeMap<String, Value>,
        ) -> Result<BTreeMap<String, Value>, String> {
            let drive = Value::concat(&[inputs["p"].slice(0, 64), Value::from_u64(1, 1)]).unwrap();
            Ok(BTreeMap::from([("p".into(), drive)]))
        }
    }
    let work = SimulationDir::new("ripple");
    let d = design(
        &work,
        "extern cell Pad(p:inout UInt<65>)
        cell Wrap(p:inout UInt<65>) {let e=place Pad(p:p)}
        cell Top(p:inout UInt<65>){let w=place Wrap(p:p)}",
    );
    let id = d.externs[0].instance;
    let mut sim = Simulator::new(&d);
    sim.register_extern(id, Ripple).unwrap();
    sim.eval_comb().unwrap();
    let top = sim.read_named("p").unwrap();
    let formal = sim.read(d.instances[id.0].ports[0].signal);
    assert_eq!(top.to_binary(), "1".repeat(65));
    assert_eq!(formal.to_binary(), "1".repeat(65));
    implement_pad(&work, "assign p[0] = 1'b1; assign p[64:1] = p[63:0];");
    compare_icarus(
        &work,
        r#"module tb; wire [64:0] p; Top dut(.*);
        initial begin #1; $display("sample %b %b",p,dut.w_inst.e_inst.p); end endmodule"#,
        &[format!("{top} {formal}")],
    );
}

#[test]
fn oscillating_inout_drive_reports_the_extern_instance() {
    struct Toggle;
    impl ExternModel for Toggle {
        fn eval(
            &mut self,
            inputs: &BTreeMap<String, Value>,
        ) -> Result<BTreeMap<String, Value>, String> {
            let drive = Value::from_u64(1, u64::from(inputs["p"].as_u64() != Some(1)));
            Ok(BTreeMap::from([("p".into(), drive)]))
        }
    }
    let work = SimulationDir::new("oscillator");
    let d = design(
        &work,
        "extern cell Pad(p:inout Bit) cell Top(p:inout Bit){let pad=place Pad(p:p)}",
    );
    let id = d.externs[0].instance;
    let mut sim = Simulator::new(&d);
    sim.register_extern(id, Toggle).unwrap();
    let error = sim.eval_comb().unwrap_err().to_string();
    assert!(
        error.contains(&d.instances[id.0].source.path) && error.contains("did not settle"),
        "{error}"
    );
}

#[test]
fn min_max_and_clog2_defaults_keep_natural_widths_under_sv_overrides() {
    let work = SimulationDir::new("min_max");
    let d = design(
        &work,
        "cell Top<A:nat=7,B:nat=3,Hi:nat=max(A,B),Lo:nat=min(A,B),
            Nested:nat=max(min(A,B),clog2(A+B)), Span:nat=max(A,B)-min(A,B),
            Fits:bool=(A == max(A,B)), Exact:bool=(clog2(A) == B),
        >(hi:out UInt<8>,lo:out UInt<8>,nested:out UInt<8>,span:out UInt<8>,
          fits:out Bit,exact:out Bit) {
            hi:=UInt<8>(Hi)
            lo:=UInt<8>(Lo)
            nested:=UInt<8>(Nested)
            span:=UInt<8>(Span)
            if Fits { fits:=1 } else { fits:=0 }
            if Exact { exact:=1 } else { exact:=0 }
        }",
    );
    let mut sim = Simulator::new(&d);
    sim.eval_comb().unwrap();
    let native: Vec<_> = [
        ("hi", 7),
        ("lo", 3),
        ("nested", 4),
        ("span", 4),
        ("fits", 1),
        ("exact", 1),
    ]
    .into_iter()
    .map(|(name, expected)| {
        let value = sim.read_named(name).unwrap();
        assert_eq!(value.as_u64(), Some(expected), "{name}");
        value.to_binary()
    })
    .collect();
    let bench = r#"module tb; wire [7:0] hi, lo, nested, span; wire fits, exact;
        Top #(.A(7), .B(3)) dut(.*);
        initial begin #1; $display("sample %b", hi); $display("sample %b", lo);
        $display("sample %b", nested); $display("sample %b", span);
        $display("sample %b", fits); $display("sample %b", exact); $finish; end endmodule"#;
    compare_icarus(&work, bench, &native);
    if tool_available("verilator") {
        // Unsized -G arguments remain 32 bits, unlike widened nat results.
        run(
            Command::new("verilator").current_dir(&work.0).args([
                "--lint-only",
                "--sv",
                "--top-module",
                "Top",
                "-GA=7",
                "-GB=3",
                "top.sv",
            ]),
            "Verilator parameter overrides",
        );
    }
}

#[test]
fn wide_natural_operands_reach_synthesis_before_clog2() {
    let work = SimulationDir::new("wide_natural_operands");
    let design = design(
        &work,
        "cell Top<N:nat=17,W:nat=clog2((N<<34)+1)>(
            x:in UInt<W>, y:out UInt<W>, z:out UInt<64>,
            a:in [clog2((N<<34)+1)]Bit,
            b:in [clog2(N*1073741824+1)]Bit,
            c:in [clog2(N+4294967296)]Bit,
            d:in [clog2(pow2(N+19))]Bit,
            e:in [min(17,clog2((N<<34)+1))]Bit,
        ){
            const K:nat=clog2(N*1073741824+1)
            signal v:UInt<K>:=not zero<UInt<K>>()
            y:=x
            z:=resize<64>(v)
        }",
    );
    let mut sim = Simulator::new(&design);
    let arrays = [("a", 39), ("b", 35), ("c", 33), ("d", 36), ("e", 17)];
    for (name, width) in arrays {
        assert_eq!(design.signal(sim.port(name).unwrap()).width as usize, width);
    }
    let x = Value::from_u64(39, u64::MAX);
    sim.drive_named("x", x.clone()).unwrap();
    sim.eval_comb().unwrap();
    assert_eq!(sim.read_named("y").unwrap(), &x);
    assert_eq!(
        sim.read_named("z").unwrap().as_u64(),
        Some((1u64 << 35) - 1)
    );
    compare_icarus(
        &work,
        r#"module tb;
            wire [38:0] y; wire [63:0] z;
            Top test(.x('1),.y(y),.z(z));
            Top #(.N(1)) overridden();
            initial begin #1;
                $display("sample %0d %0d", $bits(test.x), $bits(test.v));
                $display("sample %0d %0d %0d %0d %0d", $bits(test.a), $bits(test.b),
                         $bits(test.c), $bits(test.d), $bits(test.e));
                $display("sample %0d %0d %0d %0d %0d", $bits(overridden.a), $bits(overridden.b),
                         $bits(overridden.c), $bits(overridden.d), $bits(overridden.e));
                $finish;
            end
        endmodule"#,
        &[
            "39 35".into(),
            "39 35 33 36 17".into(),
            "35 31 33 20 17".into(),
        ],
    );
    if tool_available("verilator") {
        run(
            Command::new("verilator").current_dir(&work.0).args([
                "--lint-only",
                "--top-module",
                "Top",
                "top.sv",
            ]),
            "wide natural operand lint",
        );
    }
    if tool_available("yosys") {
        run(
            Command::new("yosys").current_dir(&work.0).args([
                "-q", "-p",
                "read_verilog -sv top.sv; hierarchy -check -top Top; proc; check -assert; write_json top.json",
            ]),
            "wide natural operand synthesis",
        );
        let data: serde_json::Value =
            serde_json::from_slice(&fs::read(work.0.join("top.json")).unwrap()).unwrap();
        let nets = &data["modules"]["Top"]["netnames"];
        for (name, width) in [("x", 39), ("y", 39), ("v", 35)].into_iter().chain(arrays) {
            assert_eq!(
                nets[name]["bits"].as_array().unwrap().len(),
                width,
                "{name}"
            );
        }
    }
}

#[test]
fn computed_actuals_keep_their_value_width_in_hardware() {
    for mode in ["place", "inplace"] {
        let work = SimulationDir::new(&format!("computed_actual_{mode}"));
        let source = "cell Add<K:nat=1>(x:in UInt<32>)->q:UInt<32>{q:=x+K}
            cell Top<N:nat=13>(x:in UInt<32>, a:out UInt<32>, b:out UInt<32>){
                let first=place Add<max(1,N)>(x:x)
                let second=place Add<pow2(clog2(N))>(x:x)
                a:=first b:=second
            }"
        .replace("place", mode);
        let design = design(&work, &source);
        let mut sim = Simulator::new(&design);
        sim.drive_named("x", Value::from_u64(32, 100)).unwrap();
        sim.eval_comb().unwrap();
        assert_eq!(sim.read_named("a").unwrap().as_u64(), Some(113));
        assert_eq!(sim.read_named("b").unwrap().as_u64(), Some(116));
        compare_icarus(
            &work,
            r#"module tb;
            wire [31:0] a,b,c,d;
            Top t(.x(100),.a(a),.b(b));
            Top #(.N(17)) u(.x(100),.a(c),.b(d));
            initial begin #1; $display("sample %0d %0d %0d %0d",a,b,c,d); $finish; end
        endmodule"#,
            &["113 116 117 132".into()],
        );
        if tool_available("verilator") {
            run(
                Command::new("verilator").current_dir(&work.0).args([
                    "--lint-only",
                    "--top-module",
                    "Top",
                    "top.sv",
                ]),
                "natural value widths at call sites",
            );
        }
    }
}

#[test]
fn symbolic_localparams_keep_high_bits_inside_clog2() {
    let work = SimulationDir::new("wide_localparams");
    let design = design(
        &work,
        "cell Top<N:nat=1>()->z:UInt<64>{
            const W:nat=clog2((N<<34)+1)
            signal x:UInt<W> := not zero<UInt<W>>()
            z:=resize<64>(x)
        }",
    );
    let mut sim = Simulator::new(&design);
    sim.eval_comb().unwrap();
    assert_eq!(
        sim.read_named("z").unwrap().as_u64(),
        Some((1u64 << 35) - 1)
    );
    let bench = r#"module tb;
        wire [63:0] a,b;
        Top #(.N(1)) first(.z(a));
        Top #(.N(17)) second(.z(b));
        initial begin #1; $display("sample %b",a); $display("sample %b",b); $finish;end
    endmodule"#;
    compare_icarus(
        &work,
        bench,
        &[
            format!("{:064b}", (1u64 << 35) - 1),
            format!("{:064b}", (1u64 << 39) - 1),
        ],
    );
    if tool_available("verilator") {
        run(
            Command::new("verilator").current_dir(&work.0).args([
                "--lint-only",
                "--top-module",
                "Top",
                "-GN=17",
                "top.sv",
            ]),
            "wide localparam lint",
        );
    }
}

#[test]
fn natural_defaults_saturate_before_later_arithmetic_on_both_sides_of_a_call() {
    fn expected(n: u64) -> Vec<String> {
        let widths = [
            n.saturating_sub(2) + 2,
            4u64.saturating_sub(n) + 2,
            n.saturating_sub(3) + 1,
        ];
        let mut outputs = widths.map(|w| format!("{:064b}", (1u64 << w) - 1)).to_vec();
        outputs.push("1111".into());
        outputs
    }

    for mode in ["place", "inplace"] {
        let work = SimulationDir::new(&format!("nat_sub_{mode}"));
        let source = "
            cell Up<N:nat,W:nat=(N-2)+2>()->q:UInt<W>{q:=not zero<UInt<W>>()}
            cell Down<N:nat,W:nat=(4-N)+2>()->q:UInt<W>{q:=not zero<UInt<W>>()}
            cell Top<N:nat=1>(x:in UInt<4>, a:out UInt<64>, b:out UInt<64>, c:out UInt<64>, d:out UInt<4>){
                let up=place Up<N,_>()
                let down=place Down<N,_>()
                const LOCAL:nat=N-2-1+1
                signal local_bits:UInt<LOCAL>:=not zero<UInt<LOCAL>>()
                a:=resize<64>(up)
                b:=resize<64>(down)
                c:=resize<64>(local_bits)
                d:=x-UInt<4>(1)
            }".replace("place", mode);
        let design = design(&work, &source);
        let mut sim = Simulator::new(&design);
        sim.drive_named("x", Value::from_u64(4, 0)).unwrap();
        sim.eval_comb().unwrap();
        let native = ["a", "b", "c", "d"].map(|p| sim.read_named(p).unwrap().to_binary());
        assert_eq!(native.as_slice(), expected(1));
        let mut bench = String::from("module tb;\n");
        let mut checks = String::new();
        let mut results = Vec::new();
        for n in [0u64, 1, 2, 3, 4, 5, 8, 13] {
            writeln!(
                bench,
                "wire [63:0] a{n},b{n},c{n}; wire [3:0] d{n};
              Top #(.N({n})) test{n}(.x(4'd0),.a(a{n}),.b(b{n}),.c(c{n}),.d(d{n}));"
            )
            .unwrap();
            for p in ["a", "b", "c", "d"] {
                writeln!(checks, "$display(\"sample %b\",{p}{n});").unwrap();
            }
            results.extend(expected(n));
        }
        writeln!(bench, "initial begin #1; {checks} $finish; end endmodule").unwrap();
        compare_icarus(&work, &bench, &results);
        if tool_available("verilator") {
            for n in ["-GN=0", "-GN=13"] {
                run(
                    Command::new("verilator").current_dir(&work.0).args([
                        "--lint-only",
                        "--top-module",
                        "Top",
                        n,
                        "top.sv",
                    ]),
                    "saturating nat lint",
                );
            }
        }
    }
}
