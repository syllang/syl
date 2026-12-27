#[path = "generic_defaults_test/depth_test.rs"]
mod depth_test;
mod support;

use support::MiddleCompiler;
use syl_emit::SystemVerilogBackend;
use syl_sim::{ParamValue, SimDesign, Simulator, Value};
use syl_syntax::format_source;

const SIZED: &str = "
cell Sized<N:nat, W:nat=max(1,clog2(N)), COUNT:nat=W+1, FLIP:bool=true, D:Domain>(
    clk:in Clock<D>, x:in UInt<COUNT>,
) -> y:UInt<COUNT> {
    if FLIP { y:=not x } else { y:=x }
}
";

fn simulate(source: &str, input: u64, expected: u64) -> String {
    let formatted = format_source(source);
    assert_eq!(format_source(&formatted), formatted);
    let design = MiddleCompiler::new()
        .compile_sources(&[&formatted])
        .unwrap_or_else(|e| panic!("{e}\n{formatted}"));
    let sim = SimDesign::from_hwir(&design, "Top", &Default::default()).unwrap();
    let mut runtime = Simulator::new(&sim);
    runtime
        .drive_named("x", Value::from_u64(16, input))
        .unwrap();
    runtime.eval_comb().unwrap();
    assert_eq!(runtime.read_named("y").unwrap().as_u64(), Some(expected));
    SystemVerilogBackend::new().emit(&design).unwrap()
}

fn reject(source: &str, message: &str) {
    let result = MiddleCompiler::new().compile_sources(&[source]);
    let Err(error) = result else {
        panic!("accepted {source}")
    };
    assert!(error.contains(message), "{source}\n{error}");
}

#[test]
fn skipped_arguments_follow_prior_values_across_place_and_inplace() {
    for mode in ["place", "inplace"] {
        for (args, width, expected) in [
            ("9,_,_,_,D", 5, 21),
            ("9,_,_,false,D", 5, 10),
            ("9,6,_,_,D", 7, 117),
            ("9,_,8,_,D", 8, 245),
        ] {
            let source = format!(
                "{SIZED} cell Top<D:Domain>(clk:in Clock<D>, x:in UInt<{width}>) -> y:UInt<{width}> {{
                    let v = {mode} Sized<{args}>(clk:clk,x:x)
                    y := v
                }}"
            );
            let rtl = simulate(&source, 10, expected);
            assert!(!rtl.contains("(_)"), "{rtl}");
            if mode == "place" && args == "9,_,_,_,D" {
                assert!(rtl.contains("Sized #(.N(9))"), "{rtl}");
            }
            reject(
                &source.replace(&format!("x:in UInt<{width}>"), "x:in UInt<1>"),
                "type mismatch",
            );
        }
    }
}

#[test]
fn explicit_constants_keep_their_call_site_scope() {
    for mode in ["place", "inplace"] {
        for (global, local) in [("const SIZE:nat=9", ""), ("", "const SIZE:nat=9")] {
            let source = format!(
                "{SIZED} {global} cell Top<D:Domain>(clk:in Clock<D>, x:in UInt<5>) -> y:UInt<5> {{
                    {local}
                    let v = {mode} Sized<SIZE,_,_,_,D>(clk:clk,x:x)
                    y := v
                }}"
            );
            simulate(&source, 10, 21);
        }
        for (global, local) in [("const _:nat=9", ""), ("", "const _:nat=9")] {
            let source = format!(
                "{global} cell Pass<W:nat=8>(x:in UInt<W>) -> y:UInt<W> {{ y := x }}
                 cell Top(x:in UInt<9>) -> y:UInt<9> {{
                    {local}
                    let v = {mode} Pass<_>(x:x)
                    y := v
                }}"
            );
            simulate(&source, 257, 257);
        }
    }
}

#[test]
fn placeholders_require_a_cell_value_default_and_preserve_static_guards() {
    for mode in ["place", "inplace"] {
        for param in ["T", "D:Domain", "N:nat", "FLAG:bool"] {
            reject(
                &format!("cell C<{param}>(){{}} cell Top(){{{mode} C<_>()}}"),
                "unbound _",
            );
        }
        reject(
            &format!(
                r#"cell C<N:nat=1, M:nat=N>(){{if M < 2 {{compile_error("bad M")}}}}
                cell Top(){{ {mode} C<_,_>() }}"#
            ),
            "bad M",
        );
    }
    reject(
        "map id<W:nat=4>(x:UInt<W>)->UInt<W>=x cell Top(x:in UInt<4>)->y:UInt<4>{y:=id<_>(x)}",
        "unbound _",
    );
    reject(
        "bundle Word<W:nat=4>{x:UInt<W>} cell Top(x:in Word<_>){}",
        "kind nat",
    );
    reject(
        "cell C<N:nat=4>(){} cell Top(){place C<_,_>()}",
        "1 generic arguments",
    );
}

#[test]
fn symbolic_defaults_follow_renamed_arguments_and_top_overrides() {
    for mode in ["place", "inplace"] {
        for (actual, width) in [
            ("N", "max(1,clog2(N))"),
            ("min(N,16)", "max(1,clog2(min(N,16)))"),
        ] {
            let src = format!(
                "cell Pass<DEPTH:nat=8,W:nat=max(1,clog2(DEPTH)),D:Domain>(
                    clk:in Clock<D>,x:in UInt<W>) -> q:UInt<W> {{ q:=not x }}
                 cell Top<N:nat=9,D:Domain>(clk:in Clock<D>,x:in UInt<{width}>) -> y:UInt<{width}> {{
                    let v={mode} Pass<{actual},_,D>(clk:clk,x:x)
                    y:=v
                 }}"
            );
            let top = format_source(&src);
            let design = MiddleCompiler::new()
                .compile_sources(&[&top])
                .unwrap_or_else(|e| panic!("{e}\n{top}"));
            let rtl = SystemVerilogBackend::new().emit(&design).unwrap();
            let wrapper = rtl
                .split("module Top ")
                .nth(1)
                .unwrap()
                .split("endmodule")
                .next()
                .unwrap();
            assert!(!wrapper.contains("[(W)-1:0]"), "{rtl}");
            for depth in [1u64, 2, 6, 8, 9, 16, 17, 33] {
                let n = if actual == "N" { depth } else { depth.min(16) };
                let w = (64 - (n - 1).leading_zeros()).max(1);
                let args = [("N".into(), ParamValue::Nat(depth))].into();
                let d = SimDesign::from_hwir(&design, "Top", &args).unwrap();
                let mut s = Simulator::new(&d);
                s.drive_named("x", Value::from_u64(w, 1)).unwrap();
                s.eval_comb().unwrap();
                assert_eq!(
                    s.read_named("y").unwrap(),
                    &Value::from_u64(w, !1),
                    "{mode} {actual} N={depth}"
                );
            }
        }
    }
}

#[test]
fn symbolic_count_defaults_match_local_arithmetic_through_multiple_layers() {
    let source = "
        cell Count<DEPTH:nat=8,C:nat=clog2(DEPTH/2+1)+1,W:nat=C+1>() -> y:UInt<W>{ y:=not zero<UInt<W>>() }
        cell Top<N:nat=9>() -> z:Bit {
            const SIZE:nat=clog2(N/2+1)+1
            const EXTRA:nat=SIZE+1
            let value=place Count<N,_,_>()
            signal expected:UInt<EXTRA> := not zero<UInt<EXTRA>>()
            z:=value eq expected
        }";
    let design = MiddleCompiler::new().compile_sources(&[source]).unwrap();
    for depth in [1, 2, 6, 8, 9, 16, 33] {
        let args = [("N".into(), ParamValue::Nat(depth))].into();
        let d = SimDesign::from_hwir(&design, "Top", &args).unwrap();
        let mut sim = Simulator::new(&d);
        sim.eval_comb().unwrap();
        assert_eq!(sim.read_named("z").unwrap().as_u64(), Some(1));
    }
}

#[test]
fn distinct_symbolic_widths_are_not_interchangeable_even_with_equal_defaults() {
    for generics in ["N:nat,M:nat", "N:nat=8,M:nat=8"] {
        for rhs in ["max(1,clog2(M))", "min(1,clog2(N))", "max(2,clog2(N))"] {
            reject(
                &format!("cell Bad<{generics}>(x:in UInt<max(1,clog2(N))>)->y:UInt<{rhs}>{{y:=x}}"),
                "type mismatch",
            );
        }
        reject(
            &format!(
                "cell Pass<X:nat,W:nat=X+1>(x:in UInt<W>){{}}
            cell Bad<{generics}>(){{ const A:nat=N+1
                signal x:UInt<A> := 0
                place Pass<M,_>(x:x) }}"
            ),
            "type mismatch",
        );
    }
}

#[test]
fn symbolic_defaults_fold_constants_in_the_declaring_package() {
    let source = "
        const EXTRA:nat=2
        cell Word<N:nat,W:nat=N+EXTRA>() -> q:UInt<W> { q:=not zero<UInt<W>>() }";
    for mode in ["place", "inplace"] {
        for (actual, width) in [
            ("M", "M+2"),
            ("min(M,EXTRA)", "min(M,7)+2"),
            ("max(1,min(M,EXTRA))", "max(1,min(M,7))+2"),
            ("bits_of<UInt<M>>()", "M+2"),
            ("bits_of<SInt<max(1,clog2(M))>>()", "max(1,clog2(M))+2"),
        ] {
            let top = format!(
                "
            use source.Word
            const EXTRA:nat=7
            cell Top<M:nat=8>()->z:Bit {{
                const WIDTH:nat={width}
                let v={mode} Word<{actual},_>()
                signal x:UInt<WIDTH>:=v
                z:=x eq not zero<UInt<WIDTH>>()
            }}"
            );
            let design = MiddleCompiler::new()
                .compile_sources_with_paths(&[
                    (vec!["source".into()], source),
                    (vec!["user".into()], &top),
                ])
                .unwrap();
            let rtl = SystemVerilogBackend::new().emit(&design).unwrap();
            assert!(!rtl.contains("EXTRA"), "{rtl}");
            let wrapper = rtl
                .split("module Top ")
                .nth(1)
                .unwrap()
                .split("endmodule")
                .next()
                .unwrap();
            assert!(!wrapper.contains("(N +"), "{rtl}");
            for m in [1, 8, 12] {
                let params = [("M".into(), ParamValue::Nat(m))].into();
                let d = SimDesign::from_hwir(&design, "Top", &params).unwrap();
                let mut sim = Simulator::new(&d);
                sim.eval_comb().unwrap();
                assert_eq!(sim.read_named("z").unwrap().as_u64(), Some(1));
            }
        }
    }
}

#[test]
fn a_failed_concrete_width_calculation_is_not_a_symbolic_dimension() {
    for mode in ["place", "inplace"] {
        for expr in ["N+1", "N*2", "min(8, N+1)"] {
            reject(
                &format!(
                    "cell Pass<N:nat,W:nat={expr}>()->q:UInt<W>{{q:=0}}
                     cell Top(){{let v={mode} Pass<18446744073709551615,_>()}}"
                ),
                "representable natural default",
            );
        }
    }
}

#[test]
fn defaults_must_not_leak_unevaluated_user_functions_into_rtl() {
    let f = "fn bump(x:nat)->nat{return x+1}";
    for expr in ["bump(N)", "min(8,bump(N)+1)", "clog2(bump(N))"] {
        reject(
            &format!("{f} cell Source<N:nat,W:nat={expr}>()->q:UInt<W>{{q:=0}}"),
            "not valid in elaboration context",
        );
    }
    let src = format!("{f} cell Top<W:nat=bump(3)>(x:in UInt<W>)->y:UInt<W>{{y:=x}}");
    let rtl = simulate(&src, 15, 15);
    assert!(!rtl.contains("bump("), "{rtl}");
}

#[test]
fn open_array_lengths_follow_renamed_defaults_through_another_cell() {
    for mode in ["place", "inplace"] {
        let src = format!(
            "cell Pass<N:nat,W:nat=N/8>(x:in [W]Bit)->q:[W]Bit{{q:=x}}
             cell Wrapper<WIDTH:nat=32>(x:in [WIDTH/8]Bit)->q:[WIDTH/8]Bit{{
                 const LANES:nat=WIDTH/8
                 let value={mode} Pass<WIDTH,_>(x:x)
                 signal copied:[LANES]Bit:=value
                 q:=copied
             }}
             cell Top<A:nat=32,B:nat=32>(x:in [A/8]Bit)->y:[A/8]Bit{{
                 let value={mode} Wrapper<A>(x:x)
                 y:=value
             }}"
        );
        let design = MiddleCompiler::new()
            .compile_sources(&[&src])
            .unwrap_or_else(|e| panic!("{e}\n{src}"));
        SystemVerilogBackend::new().emit(&design).unwrap();
        for bits in [8, 24, 32, 64, 72] {
            let params = [("A".into(), ParamValue::Nat(bits))].into();
            let d = SimDesign::from_hwir(&design, "Top", &params).unwrap();
            let mut sim = Simulator::new(&d);
            let x = Value::from_u64((bits / 8) as u32, u64::MAX);
            sim.drive_named("x", x.clone()).unwrap();
            sim.eval_comb().unwrap();
            assert_eq!(sim.read_named("y").unwrap(), &x);
        }
        reject(&src.replace("Wrapper<A>", "Wrapper<B>"), "type mismatch");
        reject(&src.replace("y:[A/8]", "y:[B/8]"), "type mismatch");
        reject(&src.replace("WIDTH/8", "WIDTH/4"), "type mismatch");
    }
}

#[test]
fn array_bounds_lower_nested_math_and_compare_positive_lengths() {
    for mode in ["place", "inplace"] {
        for (default, lanes) in [
            ("N-1", "A-1"),
            ("N-0", "A"),
            ("N-1", "max(A,1)-1"),
            ("max(1,clog2(N))+1", "max(1,clog2(A))+1"),
        ] {
            let src = format!(
                "cell Pass<N:nat=8,W:nat={default}>(x:in [W]Bit)->q:[W]Bit{{q:=x}}
                 cell Top<A:nat=8,B:nat=8>(x:in [{lanes}]Bit)->y:[{lanes}]Bit{{
                     let v={mode} Pass<A,_>(x:x)
                     y:=v
                 }}"
            );
            let design = MiddleCompiler::new()
                .compile_sources(&[&src])
                .unwrap_or_else(|e| panic!("{e}\n{src}"));
            let rtl = SystemVerilogBackend::new().emit(&design).unwrap();
            assert!(!rtl.contains("max("), "{rtl}");
            if default.contains("clog2") {
                assert!(rtl.contains("$clog2("), "{rtl}");
            }
            for a in [2u64, 3, 8, 17] {
                let width = match default {
                    "N-1" => a as u32 - 1,
                    "N-0" => a as u32,
                    _ => (64 - (a - 1).leading_zeros()).max(1) + 1,
                };
                let params = [("A".into(), ParamValue::Nat(a))].into();
                let d = SimDesign::from_hwir(&design, "Top", &params).unwrap();
                let mut sim = Simulator::new(&d);
                let x = Value::from_u64(width, u64::MAX);
                sim.drive_named("x", x.clone()).unwrap();
                sim.eval_comb().unwrap();
                assert_eq!(sim.read_named("y").unwrap(), &x);
            }
            reject(&src.replace("Pass<A,_>", "Pass<B,_>"), "type mismatch");
            if default == "N-1" {
                reject(&src.replace("W:nat=N-1", "W:nat=N-2"), "type mismatch");
            }
            if lanes == "A-1" {
                // Saturating an intermediate subtraction changes the length at A=0.
                reject(
                    &src.replace("A-1", "A-1+2").replace("N-1", "N-1+2"),
                    "type mismatch",
                );
            }
        }
    }
}

#[test]
fn natural_choices_fold_after_prior_arguments_or_require_an_explicit_override() {
    let decl = "cell Word<N:nat,W:nat=select priority{N eq 0=>1,default=>N,}>(
        x:in UInt<W>)->q:UInt<W>{q:=x}";
    for mode in ["place", "inplace"] {
        for (args, width) in [("0,_", 1), ("6,_", 6), ("M,4", 4)] {
            let top = format!(
                "{decl} cell Top<M:nat=8>(x:in UInt<{width}>)->y:UInt<{width}>{{
                let v={mode} Word<{args}>(x:x)
                y:=v
            }}"
            );
            let rtl = simulate(&top, 1, 1);
            assert!(!rtl.contains("wire [(W)-1:0] v;"), "{rtl}");
        }
        for expr in ["select priority{N eq 0=>1,default=>N,}", "N xor 3"] {
            reject(
                &format!(
                    "cell Source<N:nat,W:nat={expr}>()->q:UInt<W>{{q:=0}}
                    cell Top<M:nat=8>()->z:Bit{{let v={mode} Source<M,_>() z:=v eq 0}}"
                ),
                "concrete or arithmetic default",
            );
        }
    }
}

#[test]
fn packing_open_scalar_widths_keeps_their_arithmetic() {
    let src = "
        cell Top<N:nat>(x:in UInt<max(1,clog2(N))>)
            ->y:Bits<bits_of<UInt<max(1,clog2(N))>>()>{y:=pack(x)}";
    let design = MiddleCompiler::new().compile_sources(&[src]).unwrap();
    SystemVerilogBackend::new().emit(&design).unwrap();
    for (n, width) in [(1, 1), (8, 3), (9, 4), (64, 6)] {
        let params = [("N".into(), ParamValue::Nat(n))].into();
        let d = SimDesign::from_hwir(&design, "Top", &params).unwrap();
        let mut sim = Simulator::new(&d);
        let x = Value::from_u64(width, u64::MAX);
        sim.drive_named("x", x.clone()).unwrap();
        sim.eval_comb().unwrap();
        assert_eq!(sim.read_named("y").unwrap(), &x);
    }
}

#[test]
fn nested_inplace_arguments_are_substituted_once() {
    for actual in ["X", "max(1,X)"] {
        let ty = actual.replace('X', "M");
        let src = format!(
            "
            cell Pass<W:nat>(x:in UInt<W>)->q:UInt<W>{{q:=not x}}
            cell Middle<M:nat,X:nat>(x:in UInt<{actual}>)->q:UInt<{actual}>{{
                let v=place Pass<{actual}>(x:x)
                q:=v
            }}
            cell Top<M:nat=8>(x:in UInt<{ty}>)->y:UInt<{ty}>{{
                let result=inplace Middle<3,M>(x:x)
                y:=result
            }}"
        );
        let design = MiddleCompiler::new().compile_sources(&[&src]).unwrap();
        SystemVerilogBackend::new().emit(&design).unwrap();
        for width in [5, 8, 12] {
            let params = [("M".into(), ParamValue::Nat(width))].into();
            let d = SimDesign::from_hwir(&design, "Top", &params).unwrap();
            let mut sim = Simulator::new(&d);
            sim.drive_named("x", Value::from_u64(width as u32, 1))
                .unwrap();
            sim.eval_comb().unwrap();
            assert_eq!(
                sim.read_named("y").unwrap().as_u64(),
                Some((1 << width) - 2)
            );
        }
    }
}

#[test]
fn array_results_and_type_arguments_resolve_constants_before_crossing_packages() {
    let child = "
        const M:nat=2
        const EXTRA:nat=2
        cell Pass<N:nat=8>(x:in [clog2(N+EXTRA)+1]Bit)->q:[clog2(N+EXTRA)+1]Bit{q:=x}
        cell Relay<T>(x:in T)->q:T{signal intermediate:T:=x q:=intermediate}
    ";
    for mode in ["place", "inplace"] {
        let top = format!(
            "use child.Pass
             use child.Relay
             const EXTRA:nat=7
             cell Top<M:nat=8>(
                 x:in [clog2(M+2)+1]Bit, y:out [clog2(M+2)+1]Bit,
                 a:in [M+7]Bit, b:out [M+7]Bit
             ){{
                 let result={mode} Pass<M>(x:x)
                 let copy={mode} Relay<[M+EXTRA]Bit>(x:a)
                 y:=result
                 b:=copy
             }}"
        );
        let design = MiddleCompiler::new()
            .compile_sources_with_paths(&[
                (vec!["child".into()], child),
                (vec!["user".into()], &top),
            ])
            .unwrap_or_else(|e| panic!("{e}\n{top}"));
        let rtl = SystemVerilogBackend::new().emit(&design).unwrap();
        assert!(!rtl.contains("EXTRA"), "{rtl}");
        for m in [1u64, 6, 7, 14, 15] {
            let params = [("M".into(), ParamValue::Nat(m))].into();
            let d = SimDesign::from_hwir(&design, "Top", &params).unwrap();
            let mut sim = Simulator::new(&d);
            let x = Value::from_u64(65 - (m + 1).leading_zeros(), u64::MAX);
            let a = Value::from_u64(m as u32 + 7, u64::MAX);
            sim.drive_named("x", x.clone()).unwrap();
            sim.drive_named("a", a.clone()).unwrap();
            sim.eval_comb().unwrap();
            assert_eq!(sim.read_named("y").unwrap(), &x);
            assert_eq!(sim.read_named("b").unwrap(), &a);
        }
    }
}

#[test]
fn a_child_package_constant_does_not_rebind_an_outer_parameter() {
    for ty in ["UInt<W>", "[W]Bit"] {
        let inner = ty.replace('W', "X");
        let outer = ty.replace('W', "M");
        let child = format!(
            "const M:nat=2
             cell Pass<N:nat,W:nat=N>(x:in {ty})->q:{ty}{{q:=x}}
             cell Middle<X:nat>(x:in {inner})->q:{inner}{{
                 const K:nat=M
                 let v=place Pass<X,_>(x:x)
                 q:=v
             }}"
        );
        let top = format!(
            "use child.Middle
             cell Top<M:nat=8>(x:in {outer})->y:{outer}{{
                 let result=inplace Middle<M>(x:x)
                 y:=result
             }}"
        );
        let design = MiddleCompiler::new()
            .compile_sources_with_paths(&[
                (vec!["child".into()], &child),
                (vec!["user".into()], &top),
            ])
            .unwrap();
        let rtl = SystemVerilogBackend::new().emit(&design).unwrap();
        assert!(rtl.contains("Pass #(.N(M))"), "{rtl}");
        for width in [5, 8, 12] {
            let params = [("M".into(), ParamValue::Nat(width))].into();
            let d = SimDesign::from_hwir(&design, "Top", &params).unwrap();
            let mut sim = Simulator::new(&d);
            let x = Value::from_u64(width as u32, u64::MAX);
            sim.drive_named("x", x.clone()).unwrap();
            sim.eval_comb().unwrap();
            assert_eq!(sim.read_named("y").unwrap(), &x);
        }
    }
}

#[test]
fn dependent_packed_layouts_track_the_overridden_field_widths_and_lengths() {
    for mode in ["place", "inplace"] {
        for (ty, width, expected) in [
            ("Pair<M>", "M+M+1", [3, 9, 17, 25]),
            ("[M]UInt<2>", "M*2+1", [3, 9, 17, 25]),
            ("[M+1]Bit", "M+1+1", [3, 6, 10, 14]),
            ("Row<M>", "M*2+1+1", [4, 10, 18, 26]),
            (
                "Pair<max(1,clog2(M))>",
                "max(1,clog2(M))+max(1,clog2(M))+1",
                [3, 5, 7, 9],
            ),
        ] {
            let src = format!(
                "
                @layout(packed)
                bundle Pair<T:nat>{{lo:UInt<T>,hi:UInt<T>}}
                @layout(packed)
                bundle Row<T:nat>{{bits:[T]UInt<2>,flag:Bit}}
                cell Source<N:nat,W:nat=N+1>()->q:UInt<W>{{q:=not zero<UInt<W>>()}}
                cell Top<M:nat=8,K:nat=8>()->z:Bit{{
                    const WIDTH:nat={width}
                    let v={mode} Source<bits_of<{ty}>(),_>()
                    signal expected:UInt<WIDTH>:=not zero<UInt<WIDTH>>()
                    z:=v eq expected
                }}"
            );
            let design = MiddleCompiler::new()
                .compile_sources(&[&src])
                .unwrap_or_else(|e| panic!("{e}\n{src}"));
            let rtl = SystemVerilogBackend::new().emit(&design).unwrap();
            assert!(!rtl.contains("wire [((N + 1))"), "{rtl}");
            for (m, expected_width) in [1, 4, 8, 12].into_iter().zip(expected) {
                let params = [("M".into(), ParamValue::Nat(m))].into();
                let d = SimDesign::from_hwir(&design, "Top", &params).unwrap();
                let signal = d.signals.iter().find(|s| s.source.name == "v").unwrap();
                assert_eq!(signal.width, expected_width, "{mode} {ty} M={m}");
                let mut sim = Simulator::new(&d);
                sim.eval_comb().unwrap();
                assert_eq!(sim.read_named("z").unwrap().as_u64(), Some(1));
            }
            for wrong in [width.replace('M', "K"), expected[2].to_string()] {
                reject(
                    &src.replace(&format!("WIDTH:nat={width}"), &format!("WIDTH:nat={wrong}")),
                    "type mismatch",
                );
            }
        }
    }
}

#[test]
fn impossible_natural_defaults_reject_before_emitting_a_parameter() {
    for expr in [
        "-1",
        "-N",
        "18446744073709551616",
        "18446744073709551615+N",
        "9223372036854775808*(N+1)",
        "2<<63",
        "1<<64",
        "min(8,18446744073709551615+N)",
    ] {
        reject(
            &format!("cell Top<N:nat=1,W:nat={expr}>()->y:UInt<W>{{y:=0}}"),
            "representable natural default",
        );
    }
    for mode in ["place", "inplace"] {
        for expr in ["N+1", "N*2", "N<<1"] {
            let text = format!(
                "cell Source<N:nat,W:nat={expr}>()->y:UInt<W>{{y:=0}}
                cell Top(){{let v={mode} Source<18446744073709551615,_>()}}"
            );
            reject(&text, "representable natural default");
            MiddleCompiler::new()
                .compile_sources(&[&text.replace(",_>", ",8>")])
                .unwrap();
        }
    }
    let valid = "cell Top<N:nat=0,W:nat=select priority{
        N eq 0 => 1, default=>18446744073709551615+N,}>()->y:UInt<W>{y:=0}";
    MiddleCompiler::new().compile_sources(&[valid]).unwrap();
}
