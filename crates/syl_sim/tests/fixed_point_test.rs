//! Integer reference model for the packed fixed-point library.
#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;

use std::collections::BTreeMap;
use syl_sim::{ParamValue, SimDesign, Simulator, Value};

const FIXED: &str = include_str!("../../../examples/std/fixed.syl");
type Params = BTreeMap<String, ParamValue>;

fn naturals<const N: usize>(params: [(&str, u32); N]) -> Params {
    params
        .into_iter()
        .map(|(k, v)| (k.to_owned(), ParamValue::Nat(v.into())))
        .collect()
}

fn formats(signed: bool) -> impl Iterator<Item = (u32, u32)> {
    (1..=5).flat_map(move |width| (0..=width - u32::from(signed)).map(move |f| (width, f)))
}

fn raw_values(width: u32, signed: bool) -> std::ops::Range<i64> {
    let first = if signed { -(1 << (width - 1)) } else { 0 };
    first..first + (1 << width)
}

fn drive(s: &mut Simulator, port: &str, width: u32, raw: i64) {
    s.drive_named(port, Value::from_u64(width, raw as u64))
        .unwrap();
}

fn assert_format(d: &SimDesign, w: u32, f: u32) {
    let params = &d.families[d.instances[0].template.0].parameters;
    assert_eq!(params["OUT_W"], ParamValue::Nat(w.into()));
    assert_eq!(params["OUT_F"], ParamValue::Nat(f.into()));
}

#[test]
fn every_small_pair_aligns_for_exact_sums_and_keeps_full_products() {
    let output = fixture::compile(&[("std.fixed", FIXED)]);
    for (prefix, signed) in [("S", true), ("U", false)] {
        for (aw, af) in formats(signed) {
            for (bw, bf) in formats(signed) {
                let args = naturals([("AW", aw), ("AF", af), ("BW", bw), ("BF", bf)]);
                let add = SimDesign::lower(&output, &format!("{prefix}FixedAdd"), &args).unwrap();
                let mul = SimDesign::lower(&output, &format!("{prefix}FixedMul"), &args).unwrap();
                let f = af.max(bf);
                let w = (aw - af).max(bw - bf) + f + 1;
                assert_format(&add, w, f);
                assert_format(&mul, aw + bw, af + bf);
                let mut adder = Simulator::new(&add);
                let mut multiplier = Simulator::new(&mul);
                for a in raw_values(aw, signed) {
                    for b in raw_values(bw, signed) {
                        for sim in [&mut adder, &mut multiplier] {
                            drive(sim, "a", aw, a);
                            drive(sim, "b", bw, b);
                            sim.eval_comb().unwrap();
                        }
                        let sum = (a << (f - af)) + (b << (f - bf));
                        assert_eq!(
                            adder.read_named("sum").unwrap(),
                            &Value::from_u64(w, sum as u64),
                            "{prefix}FixedAdd {args:?} a={a} b={b}"
                        );
                        assert_eq!(
                            multiplier.read_named("product").unwrap(),
                            &Value::from_u64(aw + bw, (a * b) as u64),
                            "{prefix}FixedMul {args:?} a={a} b={b}"
                        );
                    }
                }
            }
        }
    }
}

// Compute the nearest integer from the absolute ratio, then restore the sign.
// Rust integer division already truncates toward zero for negative inputs.
fn quantize(numerator: i64, denominator: i64, nearest: bool) -> i64 {
    let q = numerator / denominator;
    let twice = (numerator % denominator).abs() * 2;
    if nearest && (twice > denominator || (twice == denominator && q % 2 != 0)) {
        q + numerator.signum()
    } else {
        q
    }
}

#[test]
fn every_small_rescale_matches_rational_rounding_then_clamp_or_wrap() {
    let output = fixture::compile(&[("std.fixed", FIXED)]);
    for (top, signed) in [("SFixedRescale", true), ("UFixedRescale", false)] {
        for (w, f) in formats(signed) {
            for (ow, of) in formats(signed) {
                let bounds = raw_values(ow, signed);
                for (nearest, saturate) in
                    [(true, true), (true, false), (false, true), (false, false)]
                {
                    let mut args = naturals([("W", w), ("F", f), ("OUT_W", ow), ("OUT_F", of)]);
                    args.insert("ROUND_EVEN".into(), ParamValue::Bool(nearest));
                    args.insert("SATURATE".into(), ParamValue::Bool(saturate));
                    let d = SimDesign::lower(&output, top, &args)
                        .unwrap_or_else(|e| panic!("{top} {args:?}: {e}"));
                    let mut sim = Simulator::new(&d);
                    for raw in raw_values(w, signed) {
                        drive(&mut sim, "x", w, raw);
                        sim.eval_comb().unwrap();
                        let rounded = quantize(raw << of, 1 << f, nearest);
                        let wanted = if saturate {
                            rounded.clamp(bounds.start, bounds.end - 1)
                        } else {
                            rounded
                        };
                        assert_eq!(
                            sim.read_named("y").unwrap(),
                            &Value::from_u64(ow, wanted as u64),
                            "{top} {args:?} raw={raw} rounded={rounded}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn invalid_formats_and_inexact_overrides_fail_before_simulation() {
    let output = fixture::compile(&[("std.fixed", FIXED)]);
    for (top, key, value) in [
        ("SFixedAdd", "AW", 0),
        ("UFixedMul", "BW", 0),
        ("SFixedAdd", "AF", 8),
        ("SFixedMul", "BF", 8),
        ("UFixedAdd", "BF", 9),
        ("UFixedMul", "AF", 9),
        ("SFixedRescale", "OUT_W", 0),
        ("SFixedRescale", "F", 8),
        ("SFixedRescale", "OUT_F", 8),
        ("UFixedRescale", "F", 9),
        ("UFixedRescale", "OUT_F", 9),
        ("UFixedRescale", "W", 0),
        ("SFixedAdd", "OUT_W", 8),
        ("UFixedAdd", "OUT_F", 5),
        ("SFixedMul", "OUT_W", 17),
        ("UFixedMul", "OUT_F", 7),
        ("UFixedMul", "AW", 1u64 << 32),
        ("SFixedRescale", "OUT_W", 1u64 << 32),
    ] {
        let args = BTreeMap::from([(key.into(), ParamValue::Nat(value))]);
        assert!(
            SimDesign::lower(&output, top, &args).is_err(),
            "{top} {args:?}"
        );
    }
}

#[test]
fn signs_carries_and_sticky_rounding_cross_machine_words() {
    let output = fixture::compile(&[("std.fixed", FIXED)]);
    let limbs = |width, high, low| {
        Value::concat(&[Value::from_u64(width, high), Value::from_u64(64, low)]).unwrap()
    };
    // -2^64 times -2^64 requires a set bit at position 128.
    let d = SimDesign::lower(&output, "SFixedMul", &naturals([("AW", 65), ("AF", 32)])).unwrap();
    assert_format(&d, 130, 64);
    let mut s = Simulator::new(&d);
    for port in ["a", "b"] {
        s.drive_named(port, limbs(1, 1, 0)).unwrap();
    }
    s.eval_comb().unwrap();
    assert_eq!(
        s.read_named("product").unwrap().to_binary(),
        format!("01{}", "0".repeat(128))
    );

    let d = SimDesign::lower(&output, "UFixedAdd", &naturals([("AW", 65), ("AF", 65)])).unwrap();
    assert_format(&d, 66, 65);
    let mut s = Simulator::new(&d);
    s.drive_named("a", limbs(1, 1, u64::MAX)).unwrap();
    s.drive_named("b", Value::from_u64(65, 1)).unwrap();
    s.eval_comb().unwrap();
    assert_eq!(s.read_named("sum").unwrap(), &limbs(2, 2, 0));

    let args = naturals([("W", 68), ("F", 65), ("OUT_W", 3), ("OUT_F", 0)]);
    let d = SimDesign::lower(&output, "SFixedRescale", &args).unwrap();
    let mut s = Simulator::new(&d);
    // Each high unit is one half. The low limb distinguishes exact ties.
    for (high, low, wanted) in [
        (1, 0, 0i64),
        (3, 0, 2),
        (5, 0, 2),
        (5, 1, 3),
        (7, 0, 3),
        (15, 0, 0),
        (13, 0, -2),
        (11, 0, -2),
        (10, u64::MAX, -3),
        (9, 0, -4),
    ] {
        s.drive_named("x", limbs(4, high, low)).unwrap();
        s.eval_comb().unwrap();
        assert_eq!(
            s.read_named("y").unwrap(),
            &Value::from_u64(3, wanted as u64),
            "{high} {low}"
        );
    }
}

#[path = "fixed_point_test/fir_test.rs"]
mod fir_test;
#[path = "fixed_point_test/rtl_test.rs"]
mod rtl_test;
