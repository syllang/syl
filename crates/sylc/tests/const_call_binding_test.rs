mod support;

use support::MiddleCompiler;
use syl_emit::SystemVerilogBackend;
use syl_syntax::SourceParser;

fn emit(source: &str) -> String {
    let file = SourceParser::new(source).parse_file().expect(source);
    let design = MiddleCompiler::new().compile_files(&[file]).expect(source);
    SystemVerilogBackend::new().emit(&design).expect(source)
}

#[test]
fn positional_argument_cannot_overwrite_an_already_named_first_argument() {
    let rtl = emit(
        "fn first(a: nat, b: nat) -> nat { a }
         const N: nat = first(a: 1, 8)
         cell Top(x: in UInt<N>, y: out UInt<N>) { y := x }",
    );
    assert!(
        rtl.contains("input x,") && rtl.contains("output y"),
        "{rtl}"
    );
}

#[test]
fn direct_and_nested_calls_use_the_same_argument_order_for_port_widths() {
    for args in [
        "1, 2, 3",
        "a: 1, 2, 3",
        "1, b: 2, 3",
        "1, c: 3, 2",
        "b: 2, 1, 3",
        "c: 3, a: 1, 2",
        "b: 2, c: 3, 1",
        "c: 3, b: 2, a: 1",
    ] {
        let rtl = emit(&format!(
            "fn rank(a: nat, b: nat, c: nat) -> nat {{ a * 16 + b * 4 + c }}
             fn nested() -> nat {{ rank({args}) }}
             const DIRECT: nat = rank({args})
             const NESTED: nat = nested()
             cell Top(x: in UInt<DIRECT>, y: out UInt<NESTED>) {{ y := x }}"
        ));
        assert!(
            rtl.contains("input [26:0] x,") && rtl.contains("output [26:0] y"),
            "{args}\n{rtl}"
        );
    }
}

#[test]
fn deep_constant_aliases_keep_their_width_during_elaboration() {
    use std::fmt::Write;

    let mut source = String::new();
    for i in 0..1024 {
        writeln!(source, "const A{i} = (A{})", i + 1).unwrap();
    }
    source.push_str("const A1024 = 8\ncell Top(x: in UInt<A0>) {}");
    assert!(emit(&source).contains("input [7:0] x"));
}
