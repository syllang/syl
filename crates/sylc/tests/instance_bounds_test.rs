#[path = "support/packed_test.rs"]
mod packed;

#[test]
fn specialized_inout_writes_must_fit_the_selected_bus() {
    for write in [
        "q[7] := d",
        "if K <= 3 { q[7] := d } else { q[0] := d }",
        "if K > 3 { q[0] := d } else { q[7] := d }",
    ] {
        let source = format!(
            "cell Drive<K: nat = 3>(q: inout [pow2(K)] Bit, d: in Bit) {{
                {write}
            }}
            cell Top(q: inout [4] Bit, d: in Bit) {{ place Drive<2>(q: q, d: d) }}"
        );
        packed::reject(&source, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
    }
}

#[test]
fn inactive_write_leaves_the_other_pins_floating() {
    let source = "cell Drive<K: nat = 3>(q: inout [pow2(K)] Bit, d: in Bit) {
        if K == 3 { q[7] := d } else { q[0] := d }
    }
    cell Top(q: inout [4] Bit, d: in Bit, tap: out Bit) {
        place Drive<2>(q: q, d: d)
        tap := q[0]
    }";
    let stimulus: Vec<_> = (0..2)
        .map(|d| serde_json::json!({"drive": {"d": d}, "expect": {"tap": d}}))
        .collect();
    packed::verify(
        source,
        &stimulus,
        r#"module bench;
            wire [3:0] q;
            reg d;
            wire tap;
            Top dut(.*);
            initial begin
                for (int i = 0; i < 2; ++i) begin
                    d = i[0];
                    #1;
                    if (tap !== d || q !== {3'bzzz,d}) $fatal(1, "wrong bus %b", q);
                end
                $finish;
            end
        endmodule"#,
    );
}

const LEAF: &str = "cell Leaf<K: nat = 3>(x: in [pow2(K)] Bit, y: out Bit) { y := x[7] }";

#[test]
fn forward_explicit_parameters_and_resolve_defaults_in_their_own_scope() {
    for (formals, actual, length, local, forwarded) in [
        ("K: nat = 3", 2, "K", "", "K"),
        ("N: nat = 3", 2, "N", "", "N"),
        ("N: nat = 2, M: nat = N + 1", 1, "M", "", "M"),
        ("N: nat = 2", 1, "N + 1", "const W: nat = N + 1", "W"),
        ("N: nat = 8", 4, "clog2(N)", "", "clog2(N)"),
    ] {
        let source = format!(
            "{LEAF}
            cell Wrap<{formals}>(x: in [pow2({length})] Bit, y: out Bit) {{
                {local}
                place Leaf<{forwarded}>(x: x, y: y)
            }}
            cell Top(x: in [4] Bit, y: out Bit) {{ place Wrap<{actual}>(x: x, y: y) }}"
        );
        packed::reject(&source, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
        packed::reject(&source, "parameters supplied by this placement");
    }
    let top = format!(
        "{LEAF}
        cell Top<N: nat = 2>(x: in [pow2(N)] Bit, y: out Bit) {{ place Leaf<N>(x: x, y: y) }}"
    );
    packed::reject(&top, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
}

#[test]
fn selected_parents_propagate_child_conditions_and_local_signal_widths() {
    let leaf = "cell Local<K: nat = 3, USE: bool = false>(q: out Bit) {
        signal lanes: [pow2(K)] Bit := zero<[pow2(K)] Bit>()
        if USE { q := lanes[7] } else { q := lanes[0] }
    }";
    for body in [
        "if ACTIVE { place Local<2, true>(q: q) } else { q := zero<Bit>() }",
        "if not ACTIVE { q := zero<Bit>() } else { place Local<2, true>(q: q) }",
        "place Local<2, ACTIVE>(q: q)",
    ] {
        let source = format!(
            "{leaf}
            cell Wrap<ACTIVE: bool = false>(q: out Bit) {{ {body} }}
            cell Top(a: out Bit, b: out Bit) {{
                place Wrap<false>(q: a)
                place Wrap<true>(q: b)
            }}"
        );
        packed::reject(&source, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
    }
}

#[test]
fn unknown_outer_parameters_do_not_select_branches_or_capture_inner_defaults() {
    use packed::simulation_dir::{SimulationDir, run};
    use std::{fs, process::Command};

    let work = SimulationDir::new("unknown_parent");
    for top in [
        "cell Top<A: bool>(x: in [4] Bit, y: out Bit) {
            if A { place Leaf<2>(x: x, y: y) } else { y := x[0] }
        }",
        "cell Wrap<K: nat = 2>(x: in [pow2(K)] Bit, y: out Bit) {
            place Leaf<K>(x: x, y: y)
        }
        cell Top<K: nat>(x: in [pow2(K)] Bit, y: out Bit) {
            place Wrap<K>(x: x, y: y)
        }",
    ] {
        fs::write(work.0.join("unknown_test.syl"), format!("{LEAF}\n{top}")).unwrap();
        for args in [
            &["check", "unknown_test.syl"][..],
            &["emit", "unknown_test.syl", "--out", "unknown_test.sv"][..],
        ] {
            run(
                Command::new(env!("CARGO_BIN_EXE_sylc"))
                    .current_dir(&work.0)
                    .args(args),
                "analyze unresolved parent parameters",
            );
        }
    }
}

#[test]
fn selected_bindings_override_unused_parent_defaults_and_keep_siblings_distinct() {
    let source = format!(
        "{LEAF}
        cell Wrap<K: nat = 2, ACTIVE: bool = true>(x: in [pow2(K)] Bit, y: out Bit) {{
            if ACTIVE {{ place Leaf<K>(x: x, y: y) }} else {{ y := x[0] }}
        }}
        cell Top(x: in [8] Bit, z: in [4] Bit, a: out Bit, b: out Bit) {{
            place Wrap<3, true>(x: x, y: a)
            place Wrap<2, false>(x: z, y: b)
        }}"
    );
    let stimulus: Vec<_> = (0..4)
        .map(|i| {
            serde_json::json!({
                "drive": {"x": (i & 1) << 7, "z": i >> 1},
                "expect": {"a": i & 1, "b": i >> 1}
            })
        })
        .collect();
    packed::verify(
        &source,
        &stimulus,
        r#"module bench;
            reg [7:0] x;
            reg [3:0] z;
            wire a, b;
            Top dut(.*);
            initial begin
                for (int i = 0; i < 4; ++i) begin
                    x = (i & 1) << 7;
                    z = i >> 1;
                    #1;
                    if ({b,a} !== i[1:0]) $fatal(1, "wrong siblings at %d", i);
                end
                $finish;
            end
        endmodule"#,
    );
}

#[test]
fn generated_accesses_and_child_bindings_follow_the_selected_iteration() {
    for access in [
        "y[i] := x[7]",
        "place Local<2>(y: y[i])",
        "place Local<i>(y: y[i])",
    ] {
        let source = format!(
            "cell Local<K: nat = 3>(y: out Bit) {{
                signal data: [pow2(K)] Bit := zero<[pow2(K)] Bit>()
                y := data[7]
            }}
            cell Wrap<K: nat = 3, C: nat = 3>(x: in [pow2(K)] Bit, y: out [C] Bit) {{
                for i in 0..C {{
                    if i == 1 {{ {access} }} else {{ y[i] := x[0] }}
                }}
            }}
            cell Top(x: in [4] Bit, y: out [3] Bit) {{ place Wrap<2, 3>(x: x, y: y) }}"
        );
        packed::reject(&source, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
    }
}

#[test]
fn large_loop_checks_cover_nonempty_bodies_and_comparison_boundaries() {
    for body in [
        "q[7] := d",
        "if i == 1500 { q[7] := d }",
        "if i > 1500 && i < 1502 { q[7] := d }",
        "if i < 1500 || i > 1500 { q[0] := d } else { q[7] := d }",
    ] {
        let source = format!(
            "cell Drive<K: nat = 3, C: nat = 2>(q: inout [pow2(K)] Bit, d: in Bit) {{
                for i in 0..C {{ {body} }}
            }}
            cell Top(q: inout [4] Bit, d: in Bit) {{ place Drive<2, 100000000>(q: q, d: d) }}"
        );
        packed::reject(&source, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
    }
}

#[test]
fn shifted_guard_boundaries_survive_large_generate_loops() {
    use packed::simulation_dir::{SimulationDir, run};
    use std::{fs, process::Command};

    let design = |count: u64, guard: &str| {
        format!(
            "cell Drive<K: nat = 3, C: nat = 2, D: nat = 1>(q: inout [pow2(K)] Bit, d: in Bit) {{
            for i in 0..C {{ if {guard} {{ q[7] := d }} }}
        }}
        cell Top(q: inout [4] Bit, d: in Bit) {{
            place Drive<2, {count}, 3>(q: q, d: d)
        }}"
        )
    };
    for count in [2002, 100_000_000] {
        for guard in [
            "i + 1 == 1025",
            "1026 == 1 + (i + 1)",
            "D + i > 1026 && i + D < 1028",
        ] {
            packed::reject(&design(count, guard), "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
        }
    }

    // Neither a negative cut nor a cut at the exclusive end can activate a drive.
    let dir = SimulationDir::new("inactive_shifted_guard");
    for guard in ["i + D == 2", "C + D == D + i"] {
        fs::write(dir.0.join("drive.syl"), design(100_000_000, guard)).unwrap();
        for command in ["check", "emit"] {
            run(
                Command::new(env!("CARGO_BIN_EXE_sylc"))
                    .current_dir(&dir.0)
                    .args([command, "drive.syl"]),
                guard,
            );
        }
    }
}

#[test]
fn empty_loops_and_out_of_range_iterations_produce_no_access() {
    let source = "cell Drive<K: nat = 3, C: nat = 2>(q: inout [pow2(K)] Bit, d: in Bit) {
        for i in 0..C { q[7] := d }
        q[0] := d
    }
    cell Wrap<K: nat = 3, C: nat = 3>(x: in [pow2(K)] Bit, y: out [C] Bit) {
        for i in 0..C {
            if i == C { y[i] := x[7] } else { y[i] := x[0] }
        }
    }
    cell Top(q: inout [4] Bit, d: in Bit, tap: out Bit, x: in [4] Bit, y: out [2] Bit) {
        place Drive<2, 0>(q: q, d: d)
        place Wrap<2, 2>(x: x, y: y)
        tap := q[0]
    }";
    let stimulus: Vec<_> = (0..4)
        .map(|x| {
            serde_json::json!({
                "drive": {"x": x, "d": x >> 1},
                "expect": {"tap": x >> 1, "y": 3 * (x & 1)}
            })
        })
        .collect();
    packed::verify(
        source,
        &stimulus,
        r#"module bench;
            wire [3:0] q;
            reg d;
            wire tap;
            reg [3:0] x;
            wire [1:0] y;
            Top dut(.*);
            initial begin
                for (int i = 0; i < 4; ++i) begin
                    x = i;
                    d = i[1];
                    #1;
                    if (tap !== d || y !== {2{x[0]}}) $fatal(1, "bad outputs at %d", i);
                    if (q !== {3'bzzz,d}) $fatal(1, "unexpected drive %b", q);
                end
                $finish;
            end
        endmodule"#,
    );
}

#[test]
fn identical_replica_failures_share_one_message_per_access_and_placement() {
    use packed::simulation_dir::SimulationDir;
    use std::{fs, process::Command};

    let work = SimulationDir::new("instance_diagnostics");
    let diagnostics = |source: &str| {
        fs::write(work.0.join("bounds_test.syl"), source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&work.0)
            .args(["check", "bounds_test.syl"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        String::from_utf8(output.stderr).unwrap()
    };
    let code = "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS";
    let repeated = "cell Leaf<K: nat = 3, M: nat = 1>(y: out Bit) {
        signal data: [pow2(K)] Bit := zero<[pow2(K)] Bit>()
        if M > 0 { y := data[7] } else { y := data[0] }
    }
    cell Top<C: nat = 64>(y: out [C] Bit) {
        for i in 0..C { place Leaf<2, i>(y: y[i]) }
    }";
    let errors = diagnostics(repeated);
    assert_eq!(errors.matches(code).count(), 1, "{errors}");
    let distinct = "cell Drive<K: nat = 3>(x: in [pow2(K)] Bit, q: inout [pow2(K)] Bit) {
        q[7] := x[7]
    }
    cell Top(x: in [4] Bit, a: inout [4] Bit, b: inout [4] Bit) {
        place Drive<2>(x: x, q: a)
        place Drive<2>(x: x, q: b)
    }";
    let errors = diagnostics(distinct);
    assert_eq!(errors.matches(code).count(), 4, "{errors}");
    assert_eq!(errors.matches("idx(x,7)").count(), 2, "{errors}");
    assert_eq!(errors.matches("idx(q,7)").count(), 2, "{errors}");
    assert_eq!(errors.matches("q: a)").count(), 2, "{errors}");
    assert_eq!(errors.matches("q: b)").count(), 2, "{errors}");
    assert_eq!(errors, diagnostics(distinct));
}

#[test]
fn a_forwarded_loop_index_preserves_the_childs_constant_guard_boundary() {
    let source = "cell Leaf<K: nat = 3, M: nat = 1>(y: out Bit) {
        signal data: [pow2(K)] Bit := zero<[pow2(K)] Bit>()
        if M == 1024 { y := data[7] } else { y := data[0] }
    }
    cell Top<C: nat = 100000000>(y: out [C] Bit) {
        for i in 0..C { place Leaf<2, i>(y: y[i]) }
    }";
    packed::reject(source, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
}

#[test]
fn shifted_guard_boundaries_preserve_direct_and_endpoint_checks_when_work_is_limited() {
    let guards: String = (2..=41)
        .map(|n| format!("if i + D == {} {{ signal tap: Bit := d }}\n", n * 2))
        .collect();
    for condition in ["i == 80", "i + D == 84"] {
        let source = format!(
            "cell Drive<K: nat = 3, C: nat = 2, D: nat = 1>(q: inout [pow2(K)] Bit, d: in Bit) {{
                for i in 0..C {{
                    {guards}
                    if {condition} {{ q[7] := d }}
                }}
            }}
            cell Top(q: inout [4] Bit, d: in Bit) {{ place Drive<2, 81, 4>(q: q, d: d) }}"
        );
        check_limited_loop(&source);
    }
}

#[test]
fn shifted_inner_boundaries_cannot_hide_the_last_outer_iteration() {
    check_limited_loop(
        "cell Drive<K: nat = 3, C: nat = 2, M: nat = 2>(q: inout [pow2(K)] Bit, d: in Bit) {
            for i in 0..C {
                for j in 0..M {
                    if i + j == 480 && i == 480 { q[7] := d }
                }
            }
        }
        cell Top(q: inout [4] Bit, d: in Bit) { place Drive<2, 481, 1024>(q: q, d: d) }",
    );
}

#[test]
fn expanding_a_forwarded_index_preserves_checks_in_a_later_sibling() {
    check_limited_loop(
        "cell Tap<W: nat = 0>(d: in Bit) { signal tap: Bit := d }
        cell Drive<K: nat = 3, C: nat = 2, M: nat = 2, P: nat = 1>(q: inout [pow2(K)] Bit, d: in Bit) {
            for i in 0..C { if i + 1 == 4 { signal tap: Bit := d } }
            for j in 0..M { place Tap<j>(d: d) }
            for k in 0..P { if k == 7 { q[7] := d } }
        }
        cell Top(q: inout [4] Bit, d: in Bit) { place Drive<2, 100, 1427, 16>(q: q, d: d) }",
    );
}

fn check_limited_loop(source: &str) {
    use packed::simulation_dir::{SimulationDir, run};
    use std::{fs, process::Command};

    packed::reject(source, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
    let work = SimulationDir::new("valid_replica");
    fs::write(
        work.0.join("replica_test.syl"),
        source.replace("q[7]", "q[3]"),
    )
    .unwrap();
    run(
        Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&work.0)
            .args(["emit", "replica_test.syl", "--out", "replica_test.sv"]),
        "emit a valid generated drive within the selected width",
    );
}

#[test]
fn bit_zero_of_a_narrowed_lane_keeps_the_outer_index_check() {
    use packed::simulation_dir::SimulationDir;
    use std::{fs, process::Command};
    let work = SimulationDir::new("narrow_lane");
    for element in ["Bit", "UInt<1>"] {
        for suffix in ["[0]", "[0][0]"] {
            let leaf = format!(
                "cell Leaf<K: nat = 3>(x: in [pow2(K)] {element}, y: out Bit) {{
                    y := x[7]{suffix}
                }}"
            );
            let source = format!(
                "{leaf}
                cell Top(x: in [4] {element}, y: out Bit) {{ place Leaf<2>(x: x, y: y) }}"
            );
            packed::reject(&source, "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
            fs::write(work.0.join("leaf.syl"), leaf).unwrap();
            let result = Command::new(env!("CARGO_BIN_EXE_sylc"))
                .current_dir(&work.0)
                .args(["check", "leaf.syl", "--top", "Leaf", "--param", "K=2"])
                .output()
                .unwrap();
            let error = String::from_utf8_lossy(&result.stderr);
            assert!(
                !result.status.success() && error.contains("E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS"),
                "{source}\n{error}"
            );

            let stimulus: Vec<_> = (0..16)
                .map(|x| serde_json::json!({"drive": {"x": x}, "expect": {"y": x >> 3}}))
                .collect();
            packed::verify(
                &source.replace("x[7]", "x[3]"),
                &stimulus,
                r#"module bench;
                    reg [3:0] x;
                    wire y;
                    Top dut(.*);
                    initial begin
                        for (int i = 0; i < 16; ++i) begin
                            x = i[3:0];
                            #1;
                            if (y !== x[3]) $fatal(1, "wrong bit %b", x);
                        end
                        $finish;
                    end
                endmodule"#,
            );
        }
    }
}
