mod support;

use support::MiddleCompiler;
use syl_sim::{SimDesign, Simulator, Value};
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
