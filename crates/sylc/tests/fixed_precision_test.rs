mod support;

use support::MiddleCompiler;
use syl_emit::SystemVerilogBackend;
use syl_sim::{ParamValue, SimDesign, Simulator, Value};
use syl_syntax::format_source;

const LIB: &str = include_str!("../../../examples/std/fixed.syl");
const TOP: &str = "
use std.fixed.SFixed
use std.fixed.UFixed
use std.fixed.SFixedAdd
use std.fixed.SFixedMul
use std.fixed.SFixedRescale
use std.fixed.ROUND_NEAREST_EVEN
use std.fixed.ROUND_TOWARD_ZERO
use std.fixed.SATURATE_OVERFLOW
use std.fixed.WRAP_OVERFLOW

cell Top(a:in SFixed<8,4>, b:in SFixed<4,2>) -> y:SFixed<4,1> {
    let sum = place SFixedAdd<8,4,4,2>(a:a,b:b)
    let product = place SFixedMul<9,4,4,2>(a:sum,b:b)
    let result = place SFixedRescale<13,6,4,1,ROUND_NEAREST_EVEN,SATURATE_OVERFLOW>(x:product)
    y:=result
}
";

fn sources(top: &str) -> [(Vec<String>, &str); 2] {
    [
        (vec!["std".into(), "fixed".into()], LIB),
        (vec!["user".into()], top),
    ]
}

#[test]
fn composed_ops_keep_full_precision_up_to_an_explicit_rescale() {
    for mode in ["place", "inplace"] {
        for (policy, positive, negative) in [
            ("ROUND_NEAREST_EVEN,SATURATE_OVERFLOW", 7, 8),
            ("ROUND_TOWARD_ZERO,WRAP_OVERFLOW", 1, 11),
            ("_,WRAP_OVERFLOW", 2, 10),
        ] {
            let top = TOP
                .replace("place", mode)
                .replace("ROUND_NEAREST_EVEN,SATURATE_OVERFLOW", policy);
            let top = format_source(&top);
            let design = MiddleCompiler::new()
                .compile_sources_with_paths(&sources(&top))
                .unwrap_or_else(|e| panic!("{e}\n{top}"));
            let d = SimDesign::from_hwir(&design, "Top", &Default::default()).unwrap();
            let mut sim = Simulator::new(&d);
            // At the result scale, (a + b) * b equals 1085/32 or -700/32.
            sim.drive_named("b", Value::from_u64(4, 7)).unwrap();
            for (a, expected) in [(127, positive), (128, negative)] {
                sim.drive_named("a", Value::from_u64(8, a)).unwrap();
                sim.eval_comb().unwrap();
                assert_eq!(
                    sim.read_named("y").unwrap().as_u64(),
                    Some(expected),
                    "{mode} {policy} {a}"
                );
            }
        }
    }
}

#[test]
fn mismatched_scale_sign_and_policy_are_rejected_in_source() {
    for mode in ["place", "inplace"] {
        for (before, after, message) in [
            ("a:in SFixed<8,4>", "a:in SFixed<8,3>", "type mismatch"),
            ("b:in SFixed<4,2>", "b:in UFixed<4,2>", "type mismatch"),
            ("y:SFixed<4,1>", "y:SFixed<4,2>", "type mismatch"),
            ("SFixedMul<9,4,4,2>", "SFixedMul<9,3,4,2>", "type mismatch"),
            ("SFixedRescale<13,6", "SFixedRescale<13,5", "type mismatch"),
            ("ROUND_NEAREST_EVEN,SATURATE_OVERFLOW", "1,0", "kind bool"),
            (
                "SFixedAdd<8,4,4,2>",
                "SFixedAdd<8,4,4,2,10,4>",
                "exact sum format",
            ),
            (
                "SFixedMul<9,4,4,2>",
                "SFixedMul<9,4,4,2,13,7>",
                "exact product format",
            ),
            (
                "4,1,ROUND_NEAREST_EVEN",
                "4,4,ROUND_NEAREST_EVEN",
                "requires W > F",
            ),
        ] {
            let src = TOP.replace(before, after).replace("place", mode);
            let result = MiddleCompiler::new().compile_sources_with_paths(&sources(&src));
            let Err(error) = result else {
                panic!("accepted {src}")
            };
            assert!(error.contains(message), "{src}\n{error}");
        }
    }
}

#[test]
fn rescale_rejects_unrepresentable_storage_widths_before_rtl_emission() {
    for mode in ["place", "inplace"] {
        for width in [0, u64::from(u32::MAX) + 1] {
            let src = format!(
                "use std.fixed.SFixed
                 use std.fixed.SFixedRescale
                 cell Top(x:in SFixed<{width},0>)->y:SFixed<4,2>{{
                     let result = {mode} SFixedRescale<{width},0,4,2>(x:x)
                     y:=result
                 }}"
            );
            let Err(error) = MiddleCompiler::new().compile_sources_with_paths(&sources(&src))
            else {
                panic!("accepted {src}")
            };
            assert!(
                error.contains("positive natural bit width") || error.contains("requires W > F"),
                "{src}\n{error}",
            );
        }
    }
}

#[test]
fn parameterized_saturating_sum_tracks_both_format_parameters() {
    let src = "
    use std.fixed.SFixed
    use std.fixed.SFixedAdd
    use std.fixed.SFixedRescale
    cell Top<W:nat=8,F:nat=4>(x:in SFixed<W,F>,y:in SFixed<W,F>)->z:SFixed<W,F>{
        const SUM_W:nat=W+1
        let sum=place SFixedAdd<W,F>(a:x,b:y)
        let sat=place SFixedRescale<SUM_W,F,W,F>(x:sum)
        z:=sat
    }";
    for mode in ["place", "inplace"] {
        let top = src.replace("place", mode);
        let design = MiddleCompiler::new()
            .compile_sources_with_paths(&sources(&top))
            .unwrap();
        SystemVerilogBackend::new().emit(&design).unwrap();
        for (width, frac) in [(1u32, 0), (5, 3), (8, 4), (12, 0), (24, 23)] {
            let args = [
                ("W".into(), ParamValue::Nat(width.into())),
                ("F".into(), ParamValue::Nat(frac)),
            ]
            .into();
            let d = SimDesign::from_hwir(&design, "Top", &args).unwrap();
            let mut sim = Simulator::new(&d);
            let min = -(1i64 << (width - 1));
            let max = -min - 1;
            for x in [min, -1, 0, max] {
                for y in [min, -1, 0, max] {
                    sim.drive_named("x", Value::from_u64(width, x as u64))
                        .unwrap();
                    sim.drive_named("y", Value::from_u64(width, y as u64))
                        .unwrap();
                    sim.eval_comb().unwrap();
                    assert_eq!(
                        sim.read_named("z").unwrap(),
                        &Value::from_u64(width, (x + y).clamp(min, max) as u64)
                    );
                }
            }
        }
    }
}

#[test]
fn unsigned_product_can_be_rescaled_from_an_open_input_format() {
    let source = "
    use std.fixed.UFixed
    use std.fixed.UFixedMul
    use std.fixed.UFixedRescale
    use std.fixed.ROUND_TOWARD_ZERO
    cell Top<W:nat=8,F:nat=4>(x:in UFixed<W,F>,y:in UFixed<W,F>)->z:UFixed<W,F>{
        const PRODUCT_W:nat=W+W
        const PRODUCT_F:nat=F+F
        let product=place UFixedMul<W,F>(a:x,b:y)
        let result=place UFixedRescale<PRODUCT_W,PRODUCT_F,W,F,ROUND_TOWARD_ZERO>(x:product)
        z:=result
    }";
    for mode in ["place", "inplace"] {
        let top = source.replace("place", mode);
        let design = MiddleCompiler::new()
            .compile_sources_with_paths(&sources(&top))
            .unwrap();
        SystemVerilogBackend::new().emit(&design).unwrap();
        for (width, frac) in [(1u32, 1), (5, 4), (8, 8), (12, 0), (24, 17)] {
            let args = [
                ("W".into(), ParamValue::Nat(width.into())),
                ("F".into(), ParamValue::Nat(frac)),
            ]
            .into();
            let d = SimDesign::from_hwir(&design, "Top", &args).unwrap();
            let mut sim = Simulator::new(&d);
            let max = (1u64 << width) - 1;
            for (x, y) in [(max, max), (max, 1), (max / 2, max), (0, max)] {
                sim.drive_named("x", Value::from_u64(width, x)).unwrap();
                sim.drive_named("y", Value::from_u64(width, y)).unwrap();
                sim.eval_comb().unwrap();
                let expected = ((x * y) >> frac).min(max);
                assert_eq!(
                    sim.read_named("z").unwrap(),
                    &Value::from_u64(width, expected)
                );
            }
        }
    }
}
