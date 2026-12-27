mod support;

use support::MiddleCompiler;
use syl_emit::SystemVerilogBackend;
use syl_sim::{SimDesign, Simulator, Value};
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
