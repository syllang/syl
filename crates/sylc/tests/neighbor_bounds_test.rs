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
