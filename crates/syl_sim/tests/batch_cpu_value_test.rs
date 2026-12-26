use std::collections::BTreeMap;

use syl_elab::{ElaborationOutput, HardwareCompiler};
use syl_sema::{SemanticSession, SemanticSourceFile};
use syl_sim::{BatchCpuSimulator, SimDesign, Simulator, Value};
use syl_span::SourceId;
use syl_syntax::SourceParser;

fn compile(files: &[(&str, &str)]) -> ElaborationOutput {
    let ast: Vec<_> = files
        .iter()
        .enumerate()
        .map(|(i, (_, source))| {
            SourceParser::new_in(source, SourceId::new(i))
                .parse_file()
                .expect("fixture parses")
        })
        .collect();
    let sources = files
        .iter()
        .zip(&ast)
        .map(|((path, _), ast)| {
            SemanticSourceFile::new(path.split('.').map(str::to_owned).collect(), ast)
        })
        .collect();
    let hir = SemanticSession::new_sources(sources)
        .resolve_hir()
        .expect("fixture resolves");
    let tir = hir.check_tir().expect("fixture type checks");
    let output = HardwareCompiler::new().output_for_tir(&tir);
    assert!(output.hwir().is_some(), "{:?}", output.diagnostics());
    output
}

fn arbiter() -> SimDesign {
    SimDesign::lower(
        &compile(&[
            (
                "std.stream",
                include_str!("../../../examples/std/stream.syl"),
            ),
            (
                "std.arbiter",
                include_str!("../../../examples/std/arbiter.syl"),
            ),
        ]),
        "RoundRobinArbiter",
        &BTreeMap::new(),
    )
    .expect("arbiter lowers")
}

fn standard(top: &str, source: &str) -> SimDesign {
    let mut sources = vec![
        (
            "std.stream",
            include_str!("../../../examples/std/stream.syl"),
        ),
        ("fixture", source),
    ];
    if top == "SyncFifo" {
        sources.extend([
            ("std.cdc", include_str!("../../../examples/std/cdc.syl")),
            ("std.mem", include_str!("../../../examples/std/mem.syl")),
        ]);
    }
    SimDesign::lower(
        &compile(&sources),
        top,
        &BTreeMap::from([("T_WIDTH".into(), syl_sim::ParamValue::Nat(8))]),
    )
    .expect("standard cell lowers")
}

fn lane_array() -> SimDesign {
    let output = compile(&[
        (
            "std.stream",
            include_str!("../../../examples/std/stream.syl"),
        ),
        ("lane", include_str!("../../../examples/mvp/lane_array.syl")),
    ]);
    SimDesign::lower(
        &output,
        "LaneArray",
        &BTreeMap::from([("N".into(), syl_sim::ParamValue::Nat(1))]),
    )
    .unwrap()
}

#[test]
fn batch_round_robin_matches_independent_reference_lanes() {
    let design = arbiter();
    let mut batch = BatchCpuSimulator::new(&design, 16);
    let mut reference: Vec<_> = (0..16)
        .map(|_| Simulator::with_mode(&design, syl_sim::StateMode::TwoState))
        .collect();

    assert_eq!(batch.batch_size(), 16);
    assert_eq!(batch.batch_stride(), 16);
    batch.broadcast_named("rst", Value::from_u64(1, 1)).unwrap();
    for sim in &mut reference {
        sim.drive_named("rst", Value::from_u64(1, 1)).unwrap();
    }
    batch.tick("clk").unwrap();
    for sim in &mut reference {
        sim.tick("clk").unwrap();
    }
    batch.broadcast_named("rst", Value::from_u64(1, 0)).unwrap();
    for sim in &mut reference {
        sim.drive_named("rst", Value::from_u64(1, 0)).unwrap();
    }

    for cycle in 0..64u64 {
        for (lane, sim) in reference.iter_mut().enumerate() {
            let request = ((cycle.wrapping_mul(17) + lane as u64 * 5) ^ (cycle >> 2)) & 0xf;
            let value = Value::from_u64(4, request);
            batch.drive_named(lane, "req", value.clone()).unwrap();
            sim.drive_named("req", value).unwrap();
            let ready = Value::from_u64(1, u64::from(!(cycle + lane as u64).is_multiple_of(3)));
            batch.drive_named(lane, "ready", ready.clone()).unwrap();
            sim.drive_named("ready", ready).unwrap();
        }
        batch.eval_comb().unwrap();
        for sim in &mut reference {
            sim.eval_comb().unwrap();
        }
        for (lane, sim) in reference.iter().enumerate() {
            for name in ["grant", "grant_valid"] {
                assert_eq!(
                    batch.read_named(lane, name).unwrap(),
                    sim.read_named(name).unwrap(),
                    "cycle {cycle}, lane {lane}, output {name}"
                );
            }
        }
        batch.tick("clk").unwrap();
        for sim in &mut reference {
            sim.tick("clk").unwrap();
        }
    }
}

#[test]
fn batch_lane_array_matches_reference_lanes() {
    let design = lane_array();
    let mut batch = BatchCpuSimulator::new(&design, 4);
    let mut reference: Vec<_> = (0..4)
        .map(|_| Simulator::with_mode(&design, syl_sim::StateMode::TwoState))
        .collect();
    for (lane, sim) in reference.iter_mut().enumerate() {
        for (name, width, value) in [("rst", 1, 1), ("lane_ids", 32, lane as u64)] {
            let v = Value::from_u64(width, value);
            batch.drive_named(lane, name, v.clone()).unwrap();
            sim.drive_named(name, v).unwrap();
        }
    }
    batch.tick("clk").unwrap();
    for sim in &mut reference {
        sim.tick("clk").unwrap();
    }
    for (lane, sim) in reference.iter_mut().enumerate() {
        let v = Value::from_u64(1, 0);
        batch.drive_named(lane, "rst", v.clone()).unwrap();
        sim.drive_named("rst", v).unwrap();
    }
    for cycle in 0..32u64 {
        for (lane, sim) in reference.iter_mut().enumerate() {
            let payload = ((cycle * 13 + lane as u64 * 7) << 8) | (lane as u64 + 1);
            for (name, width, value) in [
                ("in_streams_payload", 164, payload),
                ("in_streams_valid", 4, (cycle + lane as u64) & 3),
                ("out_streams_ready", 4, ((cycle >> 1) + lane as u64) & 0xf),
            ] {
                let v = Value::from_u64(width, value);
                batch.drive_named(lane, name, v.clone()).unwrap();
                sim.drive_named(name, v).unwrap();
            }
        }
        batch.eval_comb().unwrap();
        for sim in &mut reference {
            sim.eval_comb().unwrap();
        }
        for (lane, sim) in reference.iter().enumerate() {
            for name in [
                "out_streams_payload",
                "out_streams_valid",
                "in_streams_ready",
            ] {
                assert_eq!(
                    batch.read_named(lane, name).unwrap(),
                    sim.read_named(name).unwrap(),
                    "cycle {cycle}, lane {lane}, {name}"
                );
            }
        }
        batch.tick("clk").unwrap();
        for sim in &mut reference {
            sim.tick("clk").unwrap();
        }
    }
}

#[test]
fn batch_fifo_and_ram_match_reference_lanes() {
    let fifo = standard("SyncFifo", include_str!("../../../examples/std/fifo.syl"));
    let ram = standard(
        "SimpleDualPortRam",
        include_str!("../../../examples/std/mem.syl"),
    );
    for (design, outputs) in [
        (&fifo, ["rdata", "full", "empty", "count"].as_slice()),
        (&ram, ["rdata"].as_slice()),
    ] {
        let mut batch = BatchCpuSimulator::new(design, 4);
        let mut reference: Vec<_> = (0..4)
            .map(|_| Simulator::with_mode(design, syl_sim::StateMode::TwoState))
            .collect();
        let has_reset = design.top_ports().iter().any(|p| p.name == "rst");
        if has_reset {
            for (lane, sim) in reference.iter_mut().enumerate() {
                batch
                    .drive_named(lane, "rst", Value::from_u64(1, 1))
                    .unwrap();
                sim.drive_named("rst", Value::from_u64(1, 1)).unwrap();
            }
            batch.tick("clk").unwrap();
            for sim in &mut reference {
                sim.tick("clk").unwrap();
            }
            for (lane, sim) in reference.iter_mut().enumerate() {
                batch
                    .drive_named(lane, "rst", Value::from_u64(1, 0))
                    .unwrap();
                sim.drive_named("rst", Value::from_u64(1, 0)).unwrap();
            }
        }
        for cycle in 0..48u64 {
            for (lane, sim) in reference.iter_mut().enumerate() {
                if design.top_ports().iter().any(|p| p.name == "push") {
                    let push = !(cycle + lane as u64).is_multiple_of(3);
                    let pop = (cycle + lane as u64).is_multiple_of(4);
                    let data = (cycle * 7 + lane as u64) & 255;
                    for (name, value) in
                        [("push", push as u64), ("pop", pop as u64), ("wdata", data)]
                    {
                        let v = Value::from_u64(if name == "wdata" { 8 } else { 1 }, value);
                        batch.drive_named(lane, name, v.clone()).unwrap();
                        sim.drive_named(name, v).unwrap();
                    }
                } else {
                    let we = cycle % 3 != 0;
                    let re = cycle % 2 == 0;
                    for (name, width, value) in [
                        ("we", 1, we as u64),
                        ("re", 1, re as u64),
                        ("waddr", 4, (cycle + lane as u64) % 16),
                        ("raddr", 4, (cycle * 3 + lane as u64) % 16),
                        ("wdata", 8, cycle + lane as u64),
                    ] {
                        let v = Value::from_u64(width, value);
                        batch.drive_named(lane, name, v.clone()).unwrap();
                        sim.drive_named(name, v).unwrap();
                    }
                }
            }
            batch.eval_comb().unwrap();
            for sim in &mut reference {
                sim.eval_comb().unwrap();
            }
            for (lane, sim) in reference.iter().enumerate() {
                for name in outputs {
                    assert_eq!(
                        batch.read_named(lane, name).unwrap(),
                        sim.read_named(name).unwrap(),
                        "cycle {cycle}, lane {lane}, {name}"
                    );
                }
            }
            batch.tick("clk").unwrap();
            for sim in &mut reference {
                sim.tick("clk").unwrap();
            }
        }
    }
}

#[test]
fn comparison_propagates_width_into_nested_fast_arithmetic() {
    let ir = compile(&[(
        "fixture",
        "cell Top(a: in UInt<8>, b: in UInt<8>, limit: in UInt<16>) -> y: Bit {
             y := (a + b) eq limit
         }",
    )]);
    let design = SimDesign::lower(&ir, "Top", &BTreeMap::new()).unwrap();
    let program = syl_sim::FastProgram::new(&design).unwrap();
    let mut batch = syl_sim::FastBatchCpuSimulator::new(&program, 2, 2);
    let mut reference = Simulator::with_mode(&design, syl_sim::StateMode::TwoState);
    let output = reference.port("y").unwrap();
    let inputs = ["a", "b", "limit"].map(|name| reference.port(name).unwrap());
    batch.for_each_tile(1, |_, tile| {
        for (id, values) in inputs.into_iter().zip([[250, 2], [10, 3], [260, 4]]) {
            tile.input_word(&program, id, 0).copy_from_slice(&values);
        }
        tile.eval_comb(&program);
        assert_eq!(tile.word(&program, output, 0), [1, 0]);
    });
    for (a, b, limit, expected) in [(250, 10, 260, 1), (2, 3, 4, 0)] {
        for (name, value) in [("a", a), ("b", b), ("limit", limit)] {
            reference
                .drive_named(name, Value::from_u64(16, value))
                .unwrap();
        }
        reference.eval_comb().unwrap();
        assert_eq!(reference.read(output).as_u64(), Some(expected));
    }
}
