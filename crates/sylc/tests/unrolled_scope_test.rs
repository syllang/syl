//! Static loop bodies are flattened into one RTL scope. Lexical locals,
//! generate labels, instance source paths and genvars must all stay distinct.

#[path = "support/packed_test.rs"]
mod packed;

use packed::simulation_dir::{SimulationDir, run};
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn each_iteration_reads_the_outer_binding_and_updates_outer_variables() {
    let source = r#"
        cell Top<A:bool=true>(d:in [2][2] Bit, q:out [2][2] Bit) {
            signal tmp:Bit := d[0][0]
            var count:nat=0
            for i in 0..2 {
                for j in 0..2 {
                    signal tmp:Bit := not tmp
                    if A { q[i][j] := tmp xor d[i][j] }
                    else { q[i][j] := not tmp xor d[i][j] }
                    count=count+1
                }
            }
            if count != 4 { compile_error("lost loop state") }
        }
    "#;
    let stimulus: Vec<_> = (0..16)
        .map(|d| {
            let q = d ^ if d & 1 == 0 { 15 } else { 0 };
            json!({"drive":{"d":d}, "expect":{"q":q}})
        })
        .collect();
    packed::verify(
        source,
        &stimulus,
        r#"module bench;
            reg [3:0] d;
            wire [3:0] q, flipped;
            Top a(.d(d), .q(q));
            Top #(.A(0)) b(.d(d), .q(flipped));
            initial for (int i=0; i<16; i++) begin
                d = i[3:0]; #1;
                if (q !== (d ^ {4{~d[0]}}) || flipped !== ~q)
                    $fatal(1, "incorrect local value for d=%b", d);
            end
        endmodule"#,
    );
}

#[test]
fn unrolled_instances_cannot_complete_one_anothers_locals() {
    let source = r#"
        bundle Pair { x:Bit y:Bit }
        cell Top(d:in [2][2] Bit, q:out [2][2] Pair) {
            for i in 0..2 {
                for j in 0..2 {
                    signal tmp:Pair
                    if i == 0 { tmp.x := d[i][j] }
                    else { tmp.y := d[i][j] }
                    q[i][j] := tmp
                }
            }
        }
    "#;
    for code in ["E_MIDDLE_UNDRIVEN_SIGNAL", "E_MIDDLE_UNDRIVEN_READ"] {
        packed::reject(source, code);
    }
    let duplicate = source.replace("q[i][j] := tmp", "tmp.x := 0 tmp.y := 1 q[i][j] := tmp");
    packed::reject(&duplicate, "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER");
}

#[test]
fn unrolling_preserves_the_namespace_of_source_declarations_and_inner_genvars() {
    let source = r#"
        cell Top<N:nat=2>(d:in [2] Bit, q:out [2] Bit) {
            signal gen_i_0_0_tmp:Bit := d[1]
            signal gen_i_0_1_tmp:Bit := d[0]
            for i in 0..2 {
                signal tmp:Bit := d[i]
                for j in 0..N { signal sample:Bit := tmp }
                q[i] := tmp
            }
        }
    "#;
    packed::verify(
        source,
        &[json!({"drive":{"d":1},"expect":{"q":1}})],
        r#"module bench;
            reg [1:0] d;
            wire [1:0] q;
            Top dut(.*);
            initial begin
                d = 2'b10; #1;
                if (q !== d || {dut.gen_i_0_0_tmp, dut.gen_i_0_1_tmp} !== d)
                    $fatal(1, "generated name collided with source");
            end
        endmodule"#,
    );
}

fn mapped(source: &str) -> (Value, Value) {
    let dir = SimulationDir::new("unrolled");
    fs::write(dir.0.join("design.syl"), source).unwrap();
    let invoke = |args: &[&str]| {
        run(
            Command::new(env!("CARGO_BIN_EXE_sylc"))
                .current_dir(&dir.0)
                .args(args),
            source,
        )
    };
    invoke(&[
        "emit",
        "design.syl",
        "--top",
        "Top",
        "--source-map",
        "map.json",
        "--out",
        "design.sv",
    ]);
    let design = fs::read_to_string(dir.0.join("design.sv")).unwrap();
    let map: Value = serde_json::from_slice(&fs::read(dir.0.join("map.json")).unwrap()).unwrap();
    let top = map["modules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "Top")
        .unwrap();
    for symbol in top["symbols"].as_array().unwrap() {
        let start = symbol["generated"]["start_byte"].as_u64().unwrap() as usize;
        let end = symbol["generated"]["end_byte"].as_u64().unwrap() as usize;
        assert_eq!(symbol["name"], &design[start..end]);
    }
    let inspected = invoke(&["inspect", "design.syl", "--top", "Top", "--json"]);
    (
        top["symbols"].clone(),
        serde_json::from_slice(&inspected.stdout).unwrap(),
    )
}

#[test]
fn nested_bound_instances_keep_their_source_and_rtl_paths() {
    for nested in [false, true] {
        let (outer, shape, index) = if nested {
            ("for i in 0..2", "[2][2]", "[i][j]")
        } else {
            ("if true", "[2]", "[j]")
        };
        let source = format!(
            "cell Gate(x:in Bit, y:out Bit) {{ signal tap:Bit := x y := tap }}
            cell Top(d:in {shape} Bit, q:out {shape} Bit) {{
                {outer} {{
                    let slots = for j in 0..2 {{ place Gate(x:d{index}, y:q{index}) }}
                }}
            }}"
        );
        let (symbols, data) = mapped(&source);
        for row in 0..if nested { 2 } else { 1 } {
            for col in 0..2 {
                let binding = if nested {
                    format!("gen_i_0_{row}_slots[{col}]")
                } else {
                    format!("slots[{col}]")
                };
                let physical = format!("gen_j_{row}_{col}_inst");
                assert!(
                    symbols
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|symbol| symbol["kind"] == "instance"
                            && symbol["name"] == physical
                            && symbol["source_name"] == binding),
                    "{symbols}"
                );
                let path = format!("Top.{binding}.tap");
                assert!(
                    data["signals"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|signal| signal["id"] == path),
                    "{path}"
                );
            }
        }
    }
}

#[test]
fn inline_paths_keep_the_unrolled_prefix_exactly_once() {
    let (_, data) = mapped(
        "cell Gate(x:in Bit) -> y:Bit { signal z:Bit := x y := z }
         cell Top(d:in [2] Bit, q:out [2] Bit) {
             for i in 0..2 { let tap = inplace Gate(x:d[i]) q[i] := tap }
         }",
    );
    for i in 0..2 {
        let path = format!("Top.gen_i_0_{i}_tap.z");
        assert!(
            data["signals"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["id"] == path),
            "{path}"
        );
    }
}
