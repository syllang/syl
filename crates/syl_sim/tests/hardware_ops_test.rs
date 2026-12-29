#[allow(dead_code)]
#[path = "../examples/bench_gpu_2d/support.rs"]
mod support;
#[path = "fixtures/trace_test.rs"]
mod trace;
use std::{fmt::Write, fs, process::Command};
use syl_sim::{
    HwDirection, SimDesign, Simulator, StateMode, Value,
    gpu_cuda::{CudaAvailability, KernelMode, cuda_availability},
};
const OPS: &str = include_str!("hardware_ops_test.syl");
fn design() -> SimDesign {
    support::lower(&support::compile(&[("ops", OPS)]), "Ops", 1)
}
fn sv(src: &str) -> String {
    let ir = support::compile(&[("ops", src)]);
    syl_emit::SystemVerilogBackend::new()
        .emit(ir.hwir().unwrap())
        .unwrap()
}

#[test]
fn signed_shift_mask_and_conversion_cpu_backends() {
    trace::check_trace("Ops", &design(), 96, None)
}

#[test]
fn four_state_signed_arithmetic_and_sparse_hex_updates() {
    let d = design();
    let mut s = Simulator::new(&d);
    let mut drive = |p, v| s.drive_named(p, Value::from_u64(32, v)).unwrap();
    for (p, v) in [
        ("clk", 0),
        ("x", 0xf7),
        ("y", 2),
        ("sh", 2),
        ("u", 0x55),
        ("addr", 0),
        ("en", 1),
        ("wm", 5),
        ("data", 0x12345678),
    ] {
        drive(p, v)
    }
    s.tick("clk").unwrap();
    for (p, v) in [
        ("quotient", 0xfc),
        ("literal", 0xfc),
        ("rem", 0xff),
        ("neg", 9),
        ("inv", 0xaa),
        ("nibble", 6),
        ("wide", 0xfff7),
        ("zeroed", 0xf7),
        ("arithmetic", 0xfd),
        ("logical", 0x15),
        ("lt", 1),
        ("gt", 0),
        ("word", 0xde34be78),
        ("old", 0xdeadbeef),
    ] {
        assert_eq!(s.read_named(p).unwrap().as_u64(), Some(v), "{p}");
    }
    s.drive_named("u", "1xz00111".parse().unwrap()).unwrap();
    s.eval_comb().unwrap();
    assert_eq!(s.read_named("inv").unwrap().to_binary(), "0xx11000");
    s.load_memory_hex("Ops.ram", "// image\n@2 1234_abcd /* jump */ @00 aB")
        .unwrap();
    assert!(s.load_memory_hex("ram", "33 @4 22").is_err());
    assert!(s.load_memory_hex("ram", "@0 nope").is_err());
    assert!(s.load_memory_hex("missing", "ff").is_err());
    assert_eq!(s.memory(syl_sim::MemId(0), 0).unwrap().as_u64(), Some(0xab));
    assert_eq!(
        s.memory(syl_sim::MemId(0), 2).unwrap().as_u64(),
        Some(0x1234abcd)
    );
}

#[test]
fn cuda_matches_each_output_after_each_edge() {
    if cuda_availability() == CudaAvailability::Unavailable {
        return;
    }
    check_cuda(&design());
    check_cuda(&boundary_design());
}

fn check_cuda(d: &SimDesign) {
    let batch = 7;
    let cycles = 20;
    let mut refs = (0..batch)
        .map(|_| Simulator::with_mode(d, StateMode::TwoState))
        .collect::<Vec<_>>();
    let mut expected = vec![];
    for c in 1..=cycles {
        for (i, s) in refs.iter_mut().enumerate() {
            support::drive(s, d, i as u32, c);
            s.tick("clk").unwrap();
        }
        for port in d
            .top_ports()
            .iter()
            .filter(|p| p.direction == HwDirection::Out)
        {
            let width = d.signal(port.signal).width;
            for low in (0..width).step_by(64) {
                expected.extend(refs.iter().map(|s| {
                    s.read(port.signal)
                        .slice(low, (width - low).min(64))
                        .as_u64()
                        .unwrap()
                }));
            }
        }
    }
    let dir = support::Temp::new();
    let bin = support::build(&dir.0, d, KernelMode::BatchPerThread);
    let json = support::run(&bin, batch, cycles, "trace");
    let samples: Vec<u64> = serde_json::from_value(json["samples"].clone()).unwrap();
    assert_eq!(samples.len(), expected.len());
    for (i, a) in samples.iter().enumerate() {
        assert_eq!(*a, expected[i], "CUDA output word {i}")
    }
}

fn check(cmd: &mut Command) {
    let res = cmd.output().unwrap();
    assert!(
        res.status.success(),
        "{cmd:?}\n{}\n{}",
        String::from_utf8_lossy(&res.stdout),
        String::from_utf8_lossy(&res.stderr)
    );
}

#[test]
fn emitted_rtl_matches_cpu_in_icarus_and_verilator() {
    let d = design();
    let mut s = Simulator::new(&d);
    let mut rtl = sv(OPS);
    assert!(rtl.contains("(* keep *)") && rtl.contains("(* ram_style = \"block\" *)"));
    assert!(rtl.contains("(addr) +: 4]"));
    rtl.push_str("\nmodule tb;\n");
    for p in d.top_ports() {
        let w = d.signal(p.signal).width;
        let kind = if p.direction == HwDirection::In {
            "reg"
        } else {
            "wire"
        };
        writeln!(rtl, "{kind} [{}:0] {};", w - 1, p.name).unwrap();
    }
    rtl.push_str("Ops dut(.*); initial begin\n");
    for (i, (x, y, u, sh, addr, wm)) in [
        (247, 2, 85, 2, 0, 5),
        (128, 255, 255, 12, 1, 9),
        (127, 129, 128, 7, 0, 10),
        (128, 3, 31, 0, 3, 15),
        (1, 2, 96, 1, 2, 0),
    ]
    .into_iter()
    .enumerate()
    {
        for (p, v) in [
            ("clk", 0),
            ("en", 1),
            ("x", x),
            ("y", y),
            ("u", u),
            ("sh", sh),
            ("addr", addr),
            ("wm", wm),
            ("data", 0x12345678 + i as u64),
        ] {
            s.drive_named(p, Value::from_u64(32, v)).unwrap();
            writeln!(rtl, "{p} = {v};").unwrap();
        }
        s.tick("clk").unwrap();
        rtl.push_str("#1 clk = 1; #1;\n");
        for p in d
            .top_ports()
            .iter()
            .filter(|p| p.direction == HwDirection::Out)
        {
            let v = s.read(p.signal);
            writeln!(
                rtl,
                "if ({} !== {}'b{}) $fatal(1, \"cycle {i} {} mismatch\");",
                p.name,
                v.width(),
                v.to_binary(),
                p.name
            )
            .unwrap();
        }
    }
    rtl.push_str("$finish; end endmodule\n");
    simulate_rtl(&rtl, true, true);
}

fn simulate_rtl(rtl: &str, four_state: bool, two_state: bool) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("test.sv"), rtl).unwrap();
    if four_state && Command::new("iverilog").arg("-V").output().is_ok() {
        check(
            Command::new("iverilog")
                .current_dir(dir.path())
                .args(["-g2012", "-s", "tb", "test.sv"]),
        );
        check(Command::new("vvp").current_dir(dir.path()).arg("a.out"));
    }
    if two_state && Command::new("verilator").arg("--version").output().is_ok() {
        check(Command::new("verilator").current_dir(dir.path()).args([
            "--binary",
            "-j",
            "4",
            "--timing",
            "-Wno-fatal",
            "--top",
            "tb",
            "test.sv",
        ]));
        check(Command::new(dir.path().join("obj_dir/Vtb")).current_dir(dir.path()));
    }
}

#[test]
fn yosys_infers_a_single_masked_block_ram() {
    if Command::new("yosys").arg("-V").output().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("test.sv"),sv(r#"
cell Ram(clk:in Clock, we:in Bit, mask:in Bits<4>, addr:in UInt<9>, data:in UInt<32>, en:in Bit)->q:UInt<32>{
    @sv_attr("ram_style","block") mem ram:[512] UInt<32>
    mem_write_masked(ram,clk,we,mask,addr,data)
    mem_read_sync(ram,clk,en,addr,q)
}"#)).unwrap();
    check(Command::new("yosys").current_dir(dir.path()).args(["-q","-p","read_verilog -sv test.sv; synth_xilinx -family xc7 -top Ram; select -assert-count 1 t:RAMB18E1"]));
}

#[test]
fn wide_shift_and_cross_limb_part_select() {
    let src="cell Wide(clk:in Clock, x:in SInt<97>,sh:in UInt<7>,a:out SInt<97>,b:out UInt<97>, c:out UInt<19>){
        a:=x>>sh
        b:=as_uint(x)>>sh
        c:=as_uint(x)[sh +: 19]
    }";
    let d = support::lower(&support::compile(&[("wide", src)]), "Wide", 1);
    trace::check_trace("Wide", &d, 24, None);
    let mut s = Simulator::new(&d);
    s.drive_named("x", Value::from_u64(97, 0)).unwrap();
    s.drive_named("sh", Value::from_u64(7, 95)).unwrap();
    s.eval_comb().unwrap();
    assert_eq!(
        s.read_named("c").unwrap().to_binary(),
        format!("{}00", "x".repeat(17))
    );
}

#[test]
fn maps_preserve_signed_inputs_and_constant_slice_limits() {
    let src = "const HI:nat=7
        map div(x:SInt<8>,y:SInt<8>)->SInt<8> = x/y
        map part(x:UInt<8>)->UInt<4> = x[HI:2+2]
        cell Check(x:in SInt<8>,y:in SInt<8>, q:out SInt<8>, upper:out UInt<4>){
            q:=div(x,y)
            upper:=part(as_uint(x))
        }";
    let d = support::lower(&support::compile(&[("map", src)]), "Check", 1);
    let mut s = Simulator::new(&d);
    s.drive_named("x", Value::from_u64(8, 248)).unwrap();
    s.drive_named("y", Value::from_u64(8, 2)).unwrap();
    s.eval_comb().unwrap();
    assert_eq!(s.read_named("q").unwrap().as_u64(), Some(252));
    assert_eq!(s.read_named("upper").unwrap().as_u64(), Some(15));
}

#[test]
fn signed_literal_and_rom_data_are_sign_extended_past_32_bits() {
    let src = "cell SignedRom(clk:in Clock,addr:in UInt<1>,q:out SInt<64>,k:out SInt<64>){
        mem rom:[2] SInt<8> = [-8,-128]
        q:=resize<64>(mem_read_comb(rom,addr))
        k:=SInt<64>(-8)/SInt<64>(2)
    }";
    let d = support::lower(&support::compile(&[("rom", src)]), "SignedRom", 1);
    let mut s = Simulator::new(&d);
    for (addr, word) in [(0, -8i64), (1, -128)] {
        s.drive_named("addr", Value::from_u64(1, addr)).unwrap();
        s.eval_comb().unwrap();
        assert_eq!(s.read_named("q").unwrap().as_u64(), Some(word as u64));
        assert_eq!(s.read_named("k").unwrap().as_u64(), Some((-4i64) as u64));
    }
    trace::check_trace("SignedRom", &d, 8, None);
}

const BOUNDARY: &str = include_str!("hardware_boundary_test.syl");

fn boundary_design() -> SimDesign {
    support::lower(&support::compile(&[("cross", BOUNDARY)]), "Cross", 1)
}

#[test]
fn wide_initialized_memories_and_unsigned_outer_operations_match_on_cpu() {
    let d = boundary_design();
    trace::check_trace("Cross", &d, 32, None);
    let mut s = Simulator::new(&d);
    for (p, v) in [
        ("clk", 0),
        ("x", 0xff_ff_80_f0),
        ("i", 6),
        ("y", 128),
        ("en", 0),
        ("wm", 0),
    ] {
        s.drive_named(p, Value::from_u64(32, v)).unwrap();
    }
    s.eval_comb().unwrap();
    assert_eq!(s.read_named("narrow").unwrap().to_binary(), "xxxxxx10");
    assert_eq!(s.read_named("p").unwrap().to_binary(), "xx11");
    assert_eq!(s.read_named("q").unwrap().to_binary(), "xx11");
    assert_eq!(s.read_named("r").unwrap().to_binary(), "xx00");
    assert_eq!(s.read_named("a").unwrap().as_u64(), Some(1));
    assert_eq!(s.read_named("b").unwrap().as_u64(), Some(127));
    assert_eq!(s.read_named("word").unwrap().to_binary(), "1".repeat(65));
    assert_eq!(
        s.read_named("ram_q").unwrap().to_binary(),
        format!("{:0128b}", 1u128 << 80)
    );
    assert_eq!(
        s.read_named("wide").unwrap().to_binary(),
        format!("{:0128b}", 0xffff_1234_5678_9abc_def0_9876_5432_1000u128)
    );
}

#[test]
fn partial_overruns_match_icarus_x_and_verilator_zero() {
    let d = boundary_design();
    for four_state in [true, false] {
        let mode = if four_state {
            StateMode::FourState
        } else {
            StateMode::TwoState
        };
        let mut sim = Simulator::with_mode(&d, mode);
        let mut rtl = sv(BOUNDARY);
        rtl.push_str("\nmodule tb;\n");
        for p in d.top_ports() {
            let kind = if p.direction == HwDirection::In {
                "reg"
            } else {
                "wire"
            };
            writeln!(
                rtl,
                "{kind} [{}:0] {};",
                d.signal(p.signal).width - 1,
                p.name
            )
            .unwrap();
        }
        rtl.push_str("Cross dut(.*); initial begin\n");
        for i in 0..16 {
            for (p, v) in [
                ("clk", 0),
                ("x", 0xff_ff_80_f0),
                ("i", i),
                ("y", if i % 2 == 0 { 80 } else { 255 }),
                ("en", 1),
                ("wm", i),
            ] {
                sim.drive_named(p, Value::from_u64(32, v)).unwrap();
                writeln!(rtl, "{p} = {v};").unwrap();
            }
            sim.tick("clk").unwrap();
            rtl.push_str("#1 clk=1; #1;\n");
            for p in d
                .top_ports()
                .iter()
                .filter(|p| p.direction == HwDirection::Out)
            {
                let v = sim.read(p.signal);
                writeln!(
                    rtl,
                    "if ({} !== {}'b{}) $fatal(1, \"cycle {i} {} mismatch %b\", {});",
                    p.name,
                    v.width(),
                    v.to_binary(),
                    p.name,
                    p.name
                )
                .unwrap();
            }
        }
        rtl.push_str("$finish; end endmodule\n");
        simulate_rtl(&rtl, four_state, !four_state);
    }
}

#[test]
fn clog2_parameter_defaults_and_wide_literals_pass_strict_lint() {
    let rtl = sv(
        "cell Dimension<D:nat=8, AW:nat=clog2(D), BW:nat=max(1,clog2(D))>(x:in UInt<AW>,y:in UInt<BW>,q:out UInt<128>){q:=0x1_0000_0000_0000_0000_0000}",
    );
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("test.sv"), &rtl).unwrap();
    if Command::new("verilator").arg("--version").output().is_ok() {
        check(Command::new("verilator").current_dir(dir.path()).args([
            "--lint-only",
            "--sv",
            "test.sv",
        ]));
    }
    if Command::new("iverilog").arg("-V").output().is_ok() {
        check(
            Command::new("iverilog")
                .current_dir(dir.path())
                .args(["-g2012", "-tnull", "test.sv"]),
        );
    }
    if Command::new("yosys").arg("-V").output().is_ok() {
        check(Command::new("yosys").current_dir(dir.path()).args([
            "-q",
            "-p",
            "read_verilog -sv test.sv; synth -top Dimension",
        ]));
    }
}

#[test]
fn symbolic_mask_and_dimension_infer_one_block_per_fpga() {
    if Command::new("yosys").arg("-V").output().is_err() {
        return;
    }
    let src = r#"cell Masked<K:nat=9,W:nat=32,L:nat=4>(clk:in Clock,en:in Bit,
        mask:in Bits<L>,addr:in UInt<max(1,clog2(pow2(K)))>,d:in UInt<W>)->q:UInt<W>{
        @sv_attr("ram_style","block")
        mem m:[pow2(K)] UInt<W>
        mem_write_masked(m,clk,en,mask,addr,d)
        mem_read_sync(m,clk,1,addr,q)
    }"#;
    let d = support::lower(&support::compile(&[("masked", src)]), "Masked", 1);
    trace::check_trace("Masked", &d, 12, None);
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("test.sv"), sv(src)).unwrap();
    for (command, primitive) in [
        ("synth_xilinx -family xc7", "RAMB18E1"),
        ("synth_ecp5", "DP16KD"),
    ] {
        check(Command::new("yosys").current_dir(dir.path()).args(["-q","-p",&format!("read_verilog -sv test.sv; {command} -top Masked; select -assert-count 1 t:{primitive}")]));
    }
}

#[test]
fn high_bit_operands_and_aggregate_constants_stay_unsigned() {
    let source = r#"
        enum Kind: UInt<3> { Ok = 0, Bad = 1 }
        @layout(packed) bundle Fault { code: Kind, address: UInt<32>, }
        cell Top(clk: in Clock, x: in UInt<32>, a: in UInt<33>,
                 y: out UInt<32>, b: out Bit, fault: out Fault) {
            y := x and 0xffff_f000
            b := a > 0x1_0000_0000
            fault := Fault { code: Kind.Bad, address: 0, }
        }"#;
    let d = support::lower(&support::compile(&[("literals", source)]), "Top", 1);
    let mut s = Simulator::new(&d);
    s.drive_named("x", Value::from_u64(32, 0xdead_beef))
        .unwrap();
    for (input, expected) in [(0, 0), (1 << 32, 0), ((1 << 32) + 1, 1)] {
        s.drive_named("a", Value::from_u64(33, input)).unwrap();
        s.eval_comb().unwrap();
        assert_eq!(s.read_named("y").unwrap().as_u64(), Some(0xdead_b000));
        assert_eq!(s.read_named("b").unwrap().as_u64(), Some(expected));
        assert_eq!(s.read_named("fault").unwrap().as_u64(), Some(1 << 32));
    }
    trace::check_trace("Top", &d, 24, None)
}

#[test]
fn signed_literals_preserve_intermediate_wrap_and_wide_negation() {
    let source = r#"
        cell Top(clk:in Clock, x:in SInt<8>, y:in SInt<80>, neg:out Bit,
                 wrapped:out Bit, reverse:out Bit, wide:out Bit) {
            neg := x < 0
            wrapped := (x + 1) < 0
            reverse := -1 eq x
            wide := y < -0x4_0000_0000_0000_0000
        }"#;
    let design = support::lower(&support::compile(&[("signed", source)]), "Top", 1);
    let mut sim = Simulator::new(&design);
    let threshold = (1u128 << 80) - (1u128 << 66);
    for (x, y) in [(127i8, threshold - 1), (-1, threshold), (-2, threshold + 1)] {
        sim.drive_named("x", Value::from_u64(8, x as u8 as u64))
            .unwrap();
        sim.drive_named("y", format!("{y:080b}").parse().unwrap())
            .unwrap();
        sim.eval_comb().unwrap();
        for (port, bit) in [
            ("neg", x < 0),
            ("wrapped", x.wrapping_add(1) < 0),
            ("reverse", x == -1),
            ("wide", y < threshold),
        ] {
            assert_eq!(
                sim.read_named(port).unwrap().as_u64(),
                Some(u64::from(bit)),
                "{port}, x={x}, y={y}"
            );
        }
    }
    trace::check_trace("Top", &design, 24, None);
}
