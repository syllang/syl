//! Bounds must follow the concrete instance even when the default bus is wider.
#[path = "guard_bounds_test/fixture_test.rs"]
mod fixture;
#[path = "support/simulation_dir_test.rs"]
mod simulation_dir;

use fixture::Design;

type Guard = (&'static str, fn(u64) -> bool);
const COUNTS: [u64; 3] = [1500, 2002, 4096];
const DIRECT: [Guard; 3] = [
    ("i + 1 == 1025", |i| i + 1 == 1025),
    ("1024 == i", |i| 1024 == i),
    ("2 * i == 2049", |i| 2 * i == 2049),
];
const ARITHMETIC: [Guard; 5] = [
    ("2 * i == 2048", |i| 2 * i == 2048),
    ("i * 2 == 2048", |i| i * 2 == 2048),
    ("i * i == 1048576", |i| i * i == 1_048_576),
    ("i + i == 2048", |i| i + i == 2048),
    ("i / 2 == 512", |i| i / 2 == 512),
];

fn drive(condition: &str) -> String {
    format!(
        "cell Drive<K: nat = 3, C: nat = 2>(q: inout [pow2(K)] Bit, d: in Bit) {{
    for i in 0..C {{
        if {condition} {{ q[7] := d }}
    }}
}}
"
    )
}

fn placed(condition: &str, count: u64) -> String {
    format!(
        "{}cell Top(q: inout [4] Bit, d: in Bit) {{
    place Drive<2, {count}>(q: q, d: d)
}}",
        drive(condition)
    )
}

#[test]
fn native_and_rtl_specializations_agree_with_exhaustive_guard_evaluation() {
    let mut active = 0;
    let mut inactive = 0;
    for (condition, predicate) in DIRECT.into_iter().chain(ARITHMETIC) {
        // Emit the reusable cell alone. Icarus then supplies the four-bit
        // specialization independently of Syl's check of the parent.
        let generic = Design::new(drive(condition));
        generic.emit("Drive");
        for count in COUNTS {
            let writes = (0..count).any(predicate);
            if writes {
                active += 1;
            } else {
                inactive += 1;
            }
            // On eight pins q[7] is legal, so its value reveals whether
            // the generated drive was active for each input.
            generic.simulate("Drive", &["--param", &format!("C={count}")], 8, writes);
            generic.elaborate_narrow_bus(count, writes);
        }
    }
    assert_eq!((active, inactive), (21, 3));
}

fn check_instance((condition, predicate): Guard, count: u64) {
    let top = Design::new(placed(condition, count));
    if (0..count).any(predicate) {
        top.reject();
    } else {
        top.check();
        top.emit("Top");
        top.simulate("Top", &[], 4, false);
        top.verify_floating_bus();
    }
}

#[test]
fn concrete_bounds_follow_the_selected_loop_body() {
    for guard in DIRECT {
        for count in COUNTS {
            check_instance(guard, count);
        }
    }
    for guard in ARITHMETIC {
        check_instance(guard, 1500);
    }
}

#[test]
fn the_iteration_at_the_exclusive_upper_bound_is_inactive() {
    for count in [0, 1, 1024, 1025] {
        check_instance(("i * 2 == 2048", |i| i * 2 == 2048), count);
    }
}
