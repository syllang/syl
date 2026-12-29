#[path = "support/packed_test.rs"]
mod packed;

use packed::simulation_dir::{SimulationDir, run};
use std::{fs, process::Command};

const BOUNDS: &str = "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS";

#[test]
fn placed_and_inlined_neighbors_match_at_singleton_and_wider_extents() {
    let source = r#"
cell Copy(x: in UInt<8>) -> y: UInt<8> { y := x }

cell Neighbors<N: nat = 4>(x: in [N]UInt<8>, ahead: out [N]UInt<8>, behind: out [N]UInt<8>) {
    for i in 0..N {
        if i + 1 != N {
            let upper = place Copy(x: x[i + 1])
            ahead[i] := upper
        } else { ahead[i] := x[i] }
        if i == 0 { behind[i] := x[i] }
        else {
            let lower = inplace Copy(x: x[i - 1])
            behind[i] := lower
        }
    }
}

cell Top(x: in [4]UInt<8>, single: in [1]UInt<8>, ahead: out [4]UInt<8>,
         behind: out [4]UInt<8>, first: out [1]UInt<8>, last: out [1]UInt<8>) {
    place Neighbors<4>(x: x, ahead: ahead, behind: behind)
    place Neighbors<1>(x: single, ahead: first, behind: last)
}
"#;
    let vectors: Vec<_> = (0..16u32)
        .map(|n| {
            let x = 0x1357_9bdf ^ (n * 0x1111_1111);
            serde_json::json!({
                "drive": {"x": x, "single": n},
                "expect": {"ahead": (x >> 8) | (x & 0xff00_0000),
                           "behind": (x << 8) | (x & 0xff), "first": n, "last": n}
            })
        })
        .collect();
    packed::verify(
        source,
        &vectors,
        r#"module bench;
            bit [31:0] x;
            bit [7:0] single;
            wire [31:0] ahead, behind;
            wire [7:0] first, last;
            Top dut(.*);
            initial begin
                for (int n = 0; n < 16; ++n) begin
                    x = 32'h13579bdf ^ (n * 32'h11111111);
                    single = n[7:0];
                    #1;
                    if (ahead !== {x[31:24], x[31:8]} || behind !== {x[23:0], x[7:0]}
                        || first !== single || last !== single)
                        $fatal(1, "wrong neighbor at %0d", n);
                end
                $finish;
            end
        endmodule"#,
    );
}

fn design(body: &str) -> String {
    format!(
        "cell Use(x:in UInt<8>) {{}}
         cell Top<N:nat=4, M:nat=4>(x:in [N]UInt<8>, matrix:in [N][M]UInt<8>, v:in UInt<8>) {{
             {body}
         }}"
    )
}

#[test]
fn reversed_comparisons_else_branches_and_independent_dimensions_prove_their_own_endpoints() {
    let work = SimulationDir::new("guarded_neighbors");
    for body in [
        "for i in 0..N { if N > 1 + i { place Use(x:x[1+i]) } }",
        "for i in 0..N { const i_0:nat=M if i+1 != N { place Use(x:x[i+1]) } }",
        "for i in 0..N { if i + 1 <= N - 1 { place Use(x:x[i+1]) } }",
        "for i in 0..N { if !(i == N - 1) { place Use(x:x[i+1]) } }",
        "for i in 0..N { if N <= i + 1 {} else { place Use(x:x[i+1]) } }",
        "for i in 0..N { if i > 0 { place Use(x:x[i-1]) } }",
        "for i in 0..N { if !(1 > i) { place Use(x:x[i-1]) } }",
        "for i in 0..N { for i in 0..N { if i + 1 < N { place Use(x:x[i+1]) } } }",
        "for i in 0..N { if i + 1 != N {
             for j in 0..M { if j + 1 != M { place Use(x:matrix[i+1][j+1]) } }
         } }",
    ] {
        fs::write(work.0.join("top_test.syl"), design(body)).unwrap();
        run(
            Command::new(env!("CARGO_BIN_EXE_sylc"))
                .current_dir(&work.0)
                .args([
                    "emit",
                    "top_test.syl",
                    "--top",
                    "Top",
                    "--out",
                    "top_test.sv",
                ]),
            body,
        );
    }
}

#[test]
fn wrong_endpoint_offset_direction_or_branch_retain_the_bounds_diagnostic() {
    for body in [
        "for i in 0..N { if i+1 <= N { place Use(x:x[i+1]) } }",
        "for i in 0..N { if !(i+1 != N) { place Use(x:x[i+1]) } }",
        "for i in 0..N { if i+1 < N {} else { place Use(x:x[i+1]) } }",
        "for i in 0..N { if i+1 != M { place Use(x:x[i+1]) } }",
        "for i in 0..M { if i+1 != N { place Use(x:x[i+1]) } }",
        "for i in 0..(N+1) { if i+1 != N { place Use(x:x[i+1]) } }",
        "for i in 0..N { if i+2 != N { place Use(x:x[i+1]) } }",
        "for i in 0..N { if i+1 != N { place Use(x:x[i+2]) } }",
        "for i in 0..N { if i+1 != N { place Use(x:x[i-1]) } }",
        "for i in 0..N { if i >= 0 { place Use(x:x[i-1]) } }",
        "for i in 0..N { if i != 0 { place Use(x:x[i-2]) } }",
        "for i in 0..N { if i+1 != N { place Use(x:x[v+1]) } }",
        "for i in 0..N { if i+1 != N || M>7 { place Use(x:x[i+1]) } }",
        "for i in 0..N { if i+1 != N { place Use(x:x[i+18446744073709551615+2]) } }",
    ] {
        packed::reject(&design(body), BOUNDS);
    }
}

#[test]
fn another_dimension_or_shadowed_index_cannot_borrow_a_guard() {
    for body in [
        "for i in 0..N { if i+1 != N { for i in 0..N { place Use(x:x[i+1]) } } }",
        "for i in 0..N { if i+1 != N { for j in 0..N { place Use(x:x[j+1]) } } }",
        "for i in 0..N { if i+1 != N {
             for j in 0..M { place Use(x:matrix[i+1][j+1]) }
         } }",
        "for i in 0..N { for j in 0..M {
             if j+1 != M { place Use(x:matrix[j+1][i]) }
         } }",
        "for i in 0..N { if i+1 != N { const i_0:nat=M place Use(x:x[i_0+1]) } }",
        "for i in 0..N { const i_0:nat=M if i_0+1 != N { place Use(x:x[i+1]) } }",
        "for i in 0..N { const N:nat=M if i+1 != N { place Use(x:x[i+1]) } }",
        "for i in 0..N { if i+1 != N { signal i_0:UInt<8> := v place Use(x:x[i_0+1]) } }",
    ] {
        packed::reject(&design(body), BOUNDS);
    }
}

#[test]
fn excluding_an_endpoint_for_a_read_does_not_prove_a_shifted_write() {
    packed::reject(
        "cell Top<N:nat = 4>(x:in [N]UInt<8>) -> y:[N]UInt<8> {
             for i in 0..N { if i + 1 < N { y[i+1] := x[i] } }
         }",
        BOUNDS,
    );
}

fn check_offset(work: &SimulationDir, source: &str, args: &[&str], accepted: bool) {
    fs::write(work.0.join("offset_test.syl"), source).unwrap();
    for action in ["check", "emit"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&work.0)
            .args([action, "offset_test.syl", "--no-std"])
            .args(args)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(i32::from(!accepted)),
            "{action} {args:?}\n{source}\n{error}"
        );
        if !accepted {
            assert!(
                error.contains(BOUNDS),
                "{action} {args:?}\n{source}\n{error}"
            );
        }
        if action == "emit" {
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).contains("module "),
                accepted,
                "{source}"
            );
        }
    }
}

#[test]
fn fixed_and_parameterized_offsets_follow_the_active_lanes() {
    let work = SimulationDir::new("offsets");
    for n in [1, 2, 4, 8] {
        for delta in [-3i32, -2, -1, 1, 2, 3] {
            for slack in [0, 1] {
                let guard = if delta < 0 {
                    format!("i >= {}", -delta - slack)
                } else {
                    let op = if slack == 0 { "<" } else { "<=" };
                    format!("i+{delta} {op} N")
                };
                let safe = (0..n).all(|i| {
                    let lane = i + delta;
                    let active = if delta < 0 {
                        lane >= -slack
                    } else {
                        lane < n + slack
                    };
                    !active || (0..n).contains(&lane)
                });
                if slack == 1 && safe {
                    // The relaxed guard still activates no lanes at this size.
                    continue;
                }
                let body = format!(
                    "(x: in [N]UInt<8>, y: out [N]UInt<8>) {{
                        for i in 0..N {{
                            if {guard} {{ y[i] := x[i{delta:+}] }} else {{ y[i] := x[i] }}
                        }}
                    }}"
                );
                let fixed = format!("cell Top{}", body.replace('N', &n.to_string()));
                let generic = format!("cell Top<N:nat=4>{body}");
                let placed = format!(
                    "cell Neighbor<N:nat=4>{body}
                     cell Top(x: in [{n}]UInt<8>, y: out [{n}]UInt<8>) {{
                         place Neighbor<{n}>(x:x, y:y)
                     }}"
                );
                check_offset(&work, &fixed, &["--top", "Top"], safe);
                check_offset(&work, &fixed, &[], safe);

                // The existing symbolic endpoint proof covers unit offsets only.
                let proven = safe && delta.abs() == 1;
                check_offset(
                    &work,
                    &generic,
                    &["--top", "Top", "--param", &format!("N={n}")],
                    proven,
                );
                check_offset(&work, &placed, &[], proven);
            }
        }
    }
}

#[test]
fn fixed_backward_reads_preserve_element_and_bit_order() {
    let source = "cell Top(x: in [8]UInt<8>, y: out [8]UInt<8>, p: in UInt<8>, b: out Bit) {
        for i in 0..8 {
            if i >= 3 { y[i] := x[i-3] } else { y[i] := x[i] }
        }
        b := p[5-2]
    }";
    let vectors: Vec<_> = (0..16u64)
        .map(|p| {
            let x = 0x7654_3210_fedc_ba98 ^ (p * 0x0101_0101_0101_0101);
            serde_json::json!({
                "drive": {"x":x, "p":p},
                "expect": {"y":(x << 24) | (x & 0xff_ffff), "b":p >> 3}
            })
        })
        .collect();
    packed::verify(
        source,
        &vectors,
        r#"module bench;
            reg [63:0] x;
            reg [7:0] p;
            wire [63:0] y;
            wire b;
            Top dut(.*);
            initial begin
                for (int n = 0; n < 16; ++n) begin
                    p = n[7:0];
                    x = 64'h76543210fedcba98 ^ {8{p}};
                    #1;
                    if (y !== {x[39:0], x[23:0]} || b !== p[3])
                        $fatal(1, "wrong backward read at %0d", n);
                end
                $finish;
            end
        endmodule"#,
    );
}

#[test]
fn subtraction_requires_a_whole_constant_read_index_and_fixed_width() {
    for index in ["1-2", "5-1", "v-1", "1-v", "v+(3-2)", "2*(3-2)"] {
        packed::reject(
            &format!("cell Top(x:in [4]UInt<8>, v:in Bit, y:out UInt<8>) {{ y:=x[{index}] }}"),
            BOUNDS,
        );
    }
    for source in [
        "cell Top(x:in [2]UInt<4>, y:out Bit) { y:=x[0][5-1] }",
        "cell Top(x:in Bit, y:inout [4]Bit) { y[2-1]:=x }",
        "cell Top<K:nat=3>(x:in [pow2(K)]Bit, y:out Bit) { y:=x[2-1] }",
    ] {
        packed::reject(source, BOUNDS);
    }
}
