//! Bounds must follow the concrete instance even when the default bus is wider.
#[path = "guard_bounds_test/fixture_test.rs"]
mod fixture;
#[path = "guard_bounds_test/hierarchy_test.rs"]
mod hierarchy;
#[path = "support/simulation_dir_test.rs"]
mod simulation_dir;

use fixture::Design;

type Guard = (&'static str, fn(u64) -> bool);
const COUNTS: [u64; 3] = [1500, 2002, 4096];
const GUARDS: [Guard; 8] = [
    ("i + 1 == 1025", |i| i + 1 == 1025),
    ("1024 == i", |i| 1024 == i),
    ("2 * i == 2049", |i| 2 * i == 2049),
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
    for (condition, predicate) in GUARDS {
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
        top.verify_bus(false);
    }
}

#[test]
fn concrete_bounds_follow_the_selected_loop_body() {
    for guard in GUARDS {
        for count in COUNTS {
            check_instance(guard, count);
        }
    }
}

#[test]
fn only_iterations_in_the_half_open_range_select_a_drive() {
    for count in [0, 1] {
        check_instance(("i * 2 == 0", |i| i * 2 == 0), count);
    }
    for count in [0, 1, 1024, 1025, 2000, 2001, 2003] {
        check_instance(("i * 2 == 2048", |i| i * 2 == 2048), count);
    }
    // Integer division selects both 1024 and 1025.
    for start in [1023, 1024, 1025, 1026] {
        let source = placed("i / 2 == 512", 4096).replace("0..C", &format!("{start}..C"));
        let top = Design::new(source);
        if (start..4096).any(|i| i / 2 == 512) {
            top.reject();
        } else {
            top.verify_bus(false);
        }
    }
}

#[test]
fn distant_intervals_in_a_hundred_million_iterations() {
    // A single interior witness, or a short interval starting there.
    // Neither endpoint of the generate loop can reveal the violation.
    let witness: u64 = 78_654_321;
    for condition in [
        format!("2 * i == {}", witness * 2),
        format!("{} == i * 2", witness * 2),
        format!("i + i == {}", witness * 2),
        format!("i / 3 == {}", witness / 3),
        format!(
            "i * 2 >= {} && i * 2 <= {}",
            witness * 2 - 1,
            witness * 2 + 1
        ),
    ] {
        Design::new(placed(&condition, 100_000_000)).reject();
    }
    // Odd values cannot be doubles. The first index yielding quotient
    // 33_333_334 would exceed the loop bound.
    for condition in [
        "2 * i == 157308643",
        "i + i == 157308643",
        "i / 3 == 33333334",
        "i * 2 >= 157308641 && i * 2 <= 157308641",
        "i * 0 == 1",
    ] {
        let top = Design::new(placed(condition, 100_000_000));
        top.check();
        top.emit("Top");
    }
}
