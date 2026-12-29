//! Black-box coverage and bit order for array elements split into fields.

#[path = "driver_projection_test/harness_test.rs"]
mod harness;
#[path = "support/simulation_dir_test.rs"]
mod simulation_dir;

use harness::{reject, verify};
use serde_json::Value;

const PAIR: &str = "bundle Pair {
    x: Bit
    y: Bit
}";
const FIELDS: &str = "q[i].x := d
        q[i].y := not d";
const WHOLE: &str = "q[i] := Pair { x: d, y: not d }";
const LENGTHS: [usize; 4] = [1, 2, 4, 16];
const MISSING: &str = "E_MIDDLE_UNDRIVEN_OUT";
const DUPLICATE: &str = "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER";
const LOCAL: &[&str] = &["E_MIDDLE_UNDRIVEN_SIGNAL", "E_MIDDLE_UNDRIVEN_READ"];

// Array index zero occupies the least significant end. Within each Pair,
// x precedes y in declaration order, so x is the more significant bit.
fn pack(lanes: usize, width: usize, word: impl Fn(usize) -> u64) -> u64 {
    (0..lanes).fold(0, |bits, i| bits | (word(i) << (i * width)))
}

fn pair(d: u64) -> u64 {
    (d << 1) | (1 - d)
}

fn source(n: usize, generic: bool, assignments: &str) -> String {
    let (params, length) = if generic {
        (format!("<N: nat = {n}>"), "N".to_owned())
    } else {
        (String::new(), n.to_string())
    };
    format!(
        "{PAIR}
cell Top{params}(d: in Bit, q: out [{length}] Pair) {{
    for i in 0..{length} {{
        {assignments}
    }}
}}
"
    )
}

#[test]
fn literal_and_generic_lengths_match_for_whole_and_split_drives() {
    for n in LENGTHS {
        for generic in [false, true] {
            for body in [WHOLE, FIELDS] {
                verify(
                    &source(n, generic, body),
                    ("d", 1),
                    ("q", 2 * n),
                    None,
                    |d| pack(n, 2, |_| pair(d)),
                );
            }
        }
    }
}

fn span<'a>(source: &'a str, location: &Value) -> &'a str {
    let offset = |key: &str| location[key].as_u64().unwrap() as usize;
    &source[offset("byte_start")..offset("byte_end")]
}

fn has_related(source: &str, diagnostic: &Value, expected: &str) -> bool {
    diagnostic["related"]
        .as_array()
        .unwrap()
        .iter()
        .any(|related| span(source, &related["location"]) == expected)
}

#[test]
fn missing_or_repeated_fields_are_diagnosed_at_the_right_source() {
    for n in LENGTHS {
        for generic in [false, true] {
            let partial = source(n, generic, "q[i].x := d");
            for d in reject(&partial, &[MISSING]) {
                assert!(d["message"].as_str().unwrap().contains(".y"), "{d}");
                assert!(span(&partial, &d["location"]).starts_with("q:"), "{d}");
                assert!(has_related(&partial, &d, "y: Bit"), "{d}");
            }

            let duplicate = source(n, generic, &format!("{FIELDS}\n        q[i].x := not d"));
            for d in reject(&duplicate, &[DUPLICATE]) {
                assert!(d["message"].as_str().unwrap().contains(".x"), "{d}");
                assert_eq!(span(&duplicate, &d["location"]), "q[i].x := not d");
                assert!(has_related(&duplicate, &d, "q[i].x := d"), "{d}");
                assert!(has_related(&duplicate, &d, "x: Bit"), "{d}");
            }
        }
    }
}

#[test]
fn separate_loops_and_a_local_array_preserve_nonuniform_lane_order() {
    // A scalar fan-out would hide a permutation of entire array elements.
    for body in [
        "for i in 0..N { q[i] := Pair { x: d[i], y: not d[i] } }",
        "for i in 0..N { q[i].y := not d[i] q[i].x := d[i] }",
        "for j in 0..N { q[j].y := not d[j] }
         for i in 0..N { q[i].x := d[i] }",
        "signal lanes: [N] Pair
         for i in 0..N { lanes[i].x := d[i] lanes[i].y := not d[i] }
         q := lanes",
    ] {
        let src = format!(
            "{PAIR}
            cell Top<N: nat = 3>(d: in [N] Bit, q: out [N] Pair) {{ {body} }}"
        );
        verify(&src, ("d", 16), ("q", 32), Some(16), |d| {
            pack(16, 2, |i| pair((d >> i) & 1))
        });
    }
}

#[test]
fn shifted_drives_start_after_the_static_prefix() {
    let shifted = |head: &str, body: &str| {
        format!(
            "{PAIR}
            cell Top<N: nat = 3>(d: in [N] Bit, q: out [N+1] Pair) {{
                {head}
                for i in 0..N {{ {body} }}
            }}"
        )
    };
    for body in [
        "q[i+1] := Pair { x:d[i], y:not d[i] }",
        "q[i+1].x := d[i] q[i+1].y := not d[i]",
    ] {
        let src = shifted("q[0].x := 1 q[0].y := 1", body);
        verify(&src, ("d", 3), ("q", 8), None, |d| {
            3 | (pack(3, 2, |i| pair((d >> i) & 1)) << 2)
        });
        reject(&shifted("q[0].x := 1", body), &[MISSING]);
    }
    reject(
        &shifted(
            "q[0] := Pair { x:1, y:1 }",
            "q[i+1].x := d[i] q[i].y := not d[i]",
        ),
        &[MISSING, DUPLICATE],
    );
}

#[test]
fn nested_fields_keep_their_offsets_inside_odd_width_words() {
    for body in [
        "q[i] := Wrap { tag: d[i], pair: Pair {x:d[i], y:not d[i]}, tail: 2 }",
        "q[i].tail := 2
         q[i].pair.x := d[i]
         q[i].tag := d[i]
         q[i].pair.y := not d[i]",
    ] {
        let src = format!(
            "{PAIR}
            bundle Wrap {{ tag: Bit, pair: Pair, tail: UInt<2> }}
            cell Top<N: nat = 3>(d: in [N] Bit, q: out [N] Wrap) {{
                for i in 0..N {{ {body} }}
            }}"
        );
        verify(&src, ("d", 3), ("q", 15), None, |d| {
            pack(3, 5, |i| {
                let bit = (d >> i) & 1;
                (bit << 4) | (pair(bit) << 2) | 2
            })
        });
    }
}

#[test]
fn nested_arrays_pack_the_inner_index_first() {
    for body in [
        "q[i][j] := Pair {x:d[i][j], y:not d[i][1]}",
        "q[i][j].x := d[i][j]
         q[i][j].y := not d[i][1]",
    ] {
        let src = format!(
            "{PAIR}
            cell Top<N: nat = 3>(d: in [N][2] Bit, q: out [N][2] Pair) {{
                for i in 0..N {{ for j in 0..2 {{ {body} }} }}
            }}"
        );
        verify(&src, ("d", 6), ("q", 12), None, |d| {
            pack(6, 2, |lane| {
                let x = (d >> lane) & 1;
                let y = 1 - ((d >> (lane | 1)) & 1);
                (x << 1) | y
            })
        });
    }
}

#[test]
fn array_fields_have_their_own_index_domain_and_offset() {
    for body in [
        "q[i] := Packet<W> { tag: 1, payload: d[i], marker: 0 }",
        "q[i].marker := 0
         for j in 0..W { q[i].payload[j] := d[i][j] }
         q[i].tag := 1",
    ] {
        let src = format!(
            "bundle Packet<W: nat> {{ tag: Bit, payload: [W] Bit, marker: Bit }}
            cell Top<N: nat = 2, W: nat = 3>(d: in [N][W] Bit, q: out [N] Packet<W>) {{
                for i in 0..N {{ {body} }}
            }}"
        );
        verify(&src, ("d", 6), ("q", 10), None, |d| {
            pack(2, 5, |i| (1 << 4) | (((d >> (3 * i)) & 7) << 1))
        });
    }
}

#[test]
fn a_replicated_array_cannot_borrow_drivers_from_other_instances() {
    let matrix = |body: &str| {
        format!(
            "{PAIR}
        cell Top<N: nat = 2>(d: in [N] Bit, q: out [N][N] Pair) {{
            for i in 0..N {{
                signal row: [N] Pair
                {body}
                q[i] := row
            }}
        }}"
        )
    };
    reject(
        &matrix(
            "for j in 0..N { row[j].x := d[i] }
                    row[i].y := not d[i]",
        ),
        LOCAL,
    );
    let row = matrix("for j in 0..N { row[j].x := d[i] row[j].y := not d[j] }");
    let transposed = format!(
        "{PAIR}
        cell Top<N: nat = 2>(d: in [N] Bit, q: out [N][N] Pair) {{
            for i in 0..N {{
                for j in 0..N {{ q[i][j].x := d[i] q[j][i].y := not d[i] }}
            }}
        }}"
    );
    for src in [row, transposed] {
        verify(&src, ("d", 3), ("q", 18), Some(3), |d| {
            pack(9, 2, |lane| {
                let x = (d >> (lane / 3)) & 1;
                let y = 1 - ((d >> (lane % 3)) & 1);
                (x << 1) | y
            })
        });
    }
}

#[test]
fn a_shadowed_local_cannot_drive_the_enclosing_declaration() {
    let src = format!(
        "{PAIR}
        cell Top<N: nat = 3>(d: in [N] Bit, q: out [N] Pair) {{
            for i in 0..N {{
                signal tmp: Pair
                if i == 0 {{ tmp.x := d[i] tmp.y := 0 }}
                else {{ tmp := Pair {{x:d[i], y:1}} }}
                q[i] := tmp
            }}
        }}"
    );
    let shadowed = src.replace("tmp.x :=", "signal tmp: Pair tmp.x :=");
    reject(&shadowed, LOCAL);
    verify(&src, ("d", 3), ("q", 6), None, |d| {
        pack(3, 2, |i| (((d >> i) & 1) << 1) | u64::from(i != 0))
    });
}

#[test]
fn every_leaf_needs_a_driver_on_each_generate_branch() {
    let cell = |body: &str| {
        format!(
            "{PAIR}
        cell Top<N: nat = 4>(d: in [N] Bit, q: out [N] Pair) {{
            for i in 0..N {{ {body} }}
        }}"
        )
    };
    for bad in [
        "if i == 0 { q[i].x := d[i] } else { q[i].y := not d[i] }",
        "if i == 0 { q[i].x := d[i] } else { q[i] := Pair {x:d[i], y:not d[i]} }",
        "q[i].x := d[i] if i + 1 != N { q[i].y := not d[i] }",
    ] {
        reject(&cell(bad), &[MISSING]);
    }
    let valid = cell(
        "if i == 0 { q[i].x := d[i] q[i].y := not d[i] }
                      else { q[i] := Pair {x:not d[i], y:d[i]} }",
    );
    verify(&valid, ("d", 4), ("q", 8), None, |d| {
        pack(4, 2, |i| pair(((d >> i) & 1) ^ u64::from(i != 0)))
    });
}

#[test]
fn overlapping_parent_and_field_are_rejected_even_in_separate_loops() {
    for drive in [
        "for j in 0..N { q[j].x := d }",
        "for i in 0..N { if i == 0 { q[i].y := d } }",
    ] {
        reject(
            &format!(
                "{PAIR}
            cell Top<N: nat = 3>(d: in Bit, q: out [N] Pair) {{
                for i in 0..N {{ {WHOLE} }}
                {drive}
            }}"
            ),
            &[DUPLICATE],
        );
    }
}

#[test]
fn equal_defaults_do_not_identify_distinct_loop_domains() {
    reject(
        &format!(
            "{PAIR}
            cell Top<N: nat = 3, M: nat = 3>(d: in [N] Bit, q: out [N] Pair) {{
                for i in 0..N {{ q[i].x := d[i] }}
                for j in 0..M {{ q[j].y := 0 }}
            }}"
        ),
        &["E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS", MISSING],
    );
    // A second loop that never selects another destination repeats the drive.
    reject(
        &source(3, true, "q[i].x := d for j in 0..2 { q[i].y := not d }"),
        &[DUPLICATE],
    );
}

fn responder(body: &str) -> String {
    format!(
        "{PAIR}
        interface Bus {{
            request: Pair
            response: Pair
            view recv {{ in request out response }}
        }}
        cell Top<N: nat = 3>(bus: in [N] Bus.recv) {{
            for i in 0..N {{ {body} }}
        }}"
    )
}

#[test]
fn reverse_view_drives_only_the_response_and_swaps_each_pair() {
    for body in [
        "bus[i].response := Pair { x:bus[i].request.y, y:bus[i].request.x }",
        "bus[i].response.y := bus[i].request.x
         bus[i].response.x := bus[i].request.y",
    ] {
        verify(
            &responder(body),
            ("bus.request", 6),
            ("bus.response", 6),
            None,
            |d| ((d & 0b010101) << 1) | ((d & 0b101010) >> 1),
        );
    }
}

#[test]
fn incoming_view_fields_cannot_fill_a_missing_reverse_driver() {
    let missing = responder("bus[i].response.x := bus[i].request.y");
    for d in reject(&missing, &[MISSING]) {
        assert!(
            d["message"].as_str().unwrap().contains("bus[*].response.y"),
            "{d}"
        );
        assert!(has_related(&missing, &d, "y: Bit"), "{d}");
    }
    reject(
        &responder(
            "bus[i].response := bus[i].request
                       bus[i].response.x := 0",
        ),
        &[DUPLICATE],
    );
    reject(
        &responder(
            "bus[i].response := bus[i].request
                       bus[i].request.x := 0",
        ),
        &["E_MIDDLE_NOT_DRIVABLE"],
    );
}
