use super::{Design, drive, placed};

#[test]
fn nested_guards_must_select_the_same_replica() {
    let nested = |condition: &str| {
        format!(
            "cell Drive<K: nat = 3, C: nat = 2, M: nat = 3>(q: inout [pow2(K)] Bit, d: in Bit) {{
    for i in 0..C {{
        for j in 0..M {{
            if {condition} {{ q[7] := d }}
        }}
    }}
}}
cell Top(q: inout [4] Bit, d: in Bit) {{
    place Drive<2, 2002>(q: q, d: d)
}}"
        )
    };
    // A coupled comparison needs an outer interval for each inner value.
    Design::new(nested("i + j == 1025 && j == 1")).reject_at(&["place Drive"], &["i=1024", "j=1"]);
    Design::new(nested("i + j == 1025 && j == 3")).verify_bus(false);
    let active = nested("i * 2 == 2048 && j * 3 == 3");
    Design::new(active.clone()).reject_at(&["place Drive"], &["i=1024", "j=1"]);
    Design::new(active.replace("q[7]", "q[3]")).verify_bus(true);
    Design::new(nested("i * 2 == 2048 && j * 3 == 4")).verify_bus(false);
    Design::new(placed("i * 2 == 2048 && i * 2 == 2050", 2002)).verify_bus(false);
}

#[test]
fn local_constants_forward_the_concrete_loop_extent_and_width() {
    let wrapped = |condition| {
        format!(
            "{}cell Relay<N: nat = 2, M: nat = 1>(q: inout [pow2(N + 1)] Bit, d: in Bit) {{
    const COUNT: nat = M + 1
    const W: nat = N + 1
    place Drive<W, COUNT>(q: q, d: d)
}}
cell Top(q: inout [4] Bit, d: in Bit) {{
    place Relay<1, 2001>(q: q, d: d)
}}",
            drive(condition)
        )
    };
    let active = wrapped("i * 2 == 2048");
    Design::new(active.clone()).reject_at(
        &["place Drive<W, COUNT>", "place Relay<1, 2001>"],
        &["C=2002", "i=1024"],
    );
    Design::new(active.replace("q[7]", "q[3]")).verify_bus(true);
    Design::new(wrapped("i * 2 == 2049")).verify_bus(false);
}

#[test]
fn loop_indices_reach_leaf_guards_through_two_placements() {
    let forwarded = |condition: &str| {
        format!(
            "cell Leaf<K: nat = 3, X: nat = 1>(q: inout [pow2(K)] Bit, d: in Bit) {{
    if {condition} {{ q[7] := d }}
}}
cell Relay<K: nat = 3, V: nat = 1>(q: inout [pow2(K)] Bit, d: in Bit) {{
    place Leaf<K, V>(q: q, d: d)
}}
cell Drive<K: nat = 3, C: nat = 2>(q: inout [pow2(K)] Bit, d: in Bit) {{
    for i in 0..C {{
        place Relay<K, i>(q: q, d: d)
    }}
}}
cell Top(q: inout [4] Bit, d: in Bit) {{
    place Drive<2, 2002>(q: q, d: d)
}}"
        )
    };
    let shifted = forwarded("X * 2 == 2050").replace(
        "place Relay<K, i>",
        "const Y: nat = i + 1 place Relay<K, Y>",
    );
    Design::new(shifted).reject_at(
        &["place Leaf<K, V>", "place Drive<2, 2002>"],
        &["X=1025", "i=1024"],
    );
    let active = forwarded("X * 2 == 2048");
    Design::new(active.clone()).reject_at(
        &["place Leaf<K, V>", "place Drive<2, 2002>"],
        &["X=1024", "i=1024"],
    );
    Design::new(active.replace("q[7]", "q[3]")).verify_bus(true);
    Design::new(forwarded("X * 2 == 2049")).verify_bus(false);
}

#[test]
fn a_budget_limit_must_not_silently_discharge_a_concrete_obligation() {
    // The non-monotonic guard has a concrete witness far from both endpoints.
    let condition = "(3 * i + 1) % 65537 == 50002";
    let hits: Vec<u64> = (0..50_000)
        .filter(|i| (3 * i + 1) % 65_537 == 50_002)
        .collect();
    assert_eq!(hits, [16_667]);
    let source = placed(condition, 50_000);
    Design::new(source.clone()).block_unproved_access("place Drive");
    // No proof of the guard is necessary when the access itself fits.
    let safe = Design::new(source.replace("q[7]", "q[3]"));
    safe.check();
    safe.emit("Top");
    safe.simulate("Top", &[], 4, true);

    let disabled = Design::new(placed(&format!("K == 3 && {condition}"), 50_000));
    disabled.check();
    disabled.emit("Top");
    disabled.simulate("Top", &[], 4, false);

    let generic = Design::new(format!(
        "{}cell Top<C: nat>(q: inout [4] Bit, d: in Bit) {{
    place Drive<2, C>(q: q, d: d)
}}",
        drive(condition)
    ));
    generic.check();
    generic.emit("Top");
    generic.simulate("Top", &["--param", "C=1024"], 4, false);
}

#[test]
fn a_forwarded_counter_can_change_the_width_even_without_any_guards() {
    // Both endpoints have eight bits, but each even replica has only four.
    Design::new(
        "cell Leaf<X: nat = 1>(y: out Bit) {
    signal q: [pow2(X % 2 + 2)] Bit := zero<[pow2(X % 2 + 2)] Bit>()
    y := q[7]
}
cell Top<C: nat = 50000>() {
    for i in 1..C { signal y: Bit place Leaf<i>(y: y) }
}
"
        .into(),
    )
    .block_unproved_access("place Leaf");
}
