use syl_sema::SemanticSession;
use syl_sema::ir::const_mir::{ConstEvalEnv, ConstMirBuilder, ConstValue};
use syl_syntax::SourceParser;

#[test]
fn scalar_arguments_and_direct_initializers_agree_in_const_mir() {
    let source = r#"
        fn keep(x:SInt<8>)->SInt<8>{ x }
        fn same(x:SInt<8>,y:SInt<8>)->bool{ x==y }
        fn read()->SInt<8>{ S }
        const S:SInt<8> = 1-3
        const A = S
        const X = keep(x:((A)))
        const Y = keep(keep(-2))
        const D = keep(1-3)
        const C = read()
        const N:nat = 1-3
        const M = 1-3
        const B:SInt<8> = N
        const P:bool = same(y:0,x:S)
        const Q:bool = same(keep((N)),keep(M))
        const R:bool = S+1 < 0
        const T:bool = same(S,1-5)
        const U:UInt<8> = 255
        const One:UInt<8> = 1
        const Two:UInt<8> = 2
        const Wrapped:UInt<8> = (U+One)/Two
        const Raw:UInt<8> = (255+1)/2
    "#;
    let file = SourceParser::new(source).parse_file().unwrap();
    let files = [file];
    let session = SemanticSession::new(&files);
    let checked = session.check();
    assert!(
        checked.diagnostics().is_empty(),
        "{:?}",
        checked.diagnostics()
    );
    let tir = checked.tir().unwrap().design();
    let builder = ConstMirBuilder::new(tir);
    let program = builder.build().unwrap();
    let mut evaluator = program.evaluator();
    for (&def, item) in tir.hir().consts() {
        let expected = match item.name.as_str() {
            "S" | "A" | "X" | "Y" | "D" | "C" => ConstValue::Nat(254),
            "P" | "T" => ConstValue::Bool(false),
            "Q" | "R" => ConstValue::Bool(true),
            "N" | "M" | "B" | "Wrapped" => ConstValue::Nat(0),
            "Raw" => ConstValue::Nat(128),
            _ => continue,
        };
        let lowered = builder.lower_const_expr(def, &item.value);
        let mut env = ConstEvalEnv::with_owner(Some(def));
        let actual = evaluator.expr_value(&lowered, &mut env).unwrap();
        assert_eq!(actual, expected, "{}", item.name);
    }
}

#[test]
fn range_check_uses_the_same_branch_as_the_folded_comparison() {
    let prefix = "fn same(a:SInt<8>,b:SInt<8>)->bool{a==b}";
    let constants = "const S:SInt<8> = (1-3) const Z:SInt<8> = 0";
    for (local, comparison) in [
        (false, "same(S,Z)"),
        (false, "same(b:Z,a:S)"),
        (false, "S==Z"),
        (false, "S+1 >= 0"),
        (true, "same(S,Z)"),
    ] {
        let declarations = format!("{constants} const P:bool={comparison}");
        let (global, local) = if local {
            ("", declarations.as_str())
        } else {
            (declarations.as_str(), "")
        };
        for (yes, no) in [(1, 257), (257, 1)] {
            let source = format!(
                "{prefix} {global} cell Top()->q:UInt<8>{{{local} if P{{q:={yes}}}else{{q:={no}}}}}"
            );
            let file = SourceParser::new(&source).parse_file().unwrap();
            let diagnostics = SemanticSession::new(&[file]).diagnostics();
            if no == 1 {
                assert!(diagnostics.is_empty(), "{source}\n{diagnostics:?}");
            } else {
                let [error] = diagnostics.as_slice() else {
                    panic!("{source}\n{diagnostics:?}");
                };
                assert_eq!(error.code.as_deref(), Some("E_MIDDLE_LITERAL_OUT_OF_RANGE"));
                assert_eq!(&source[error.span.start..error.span.end], "257");
            }
        }
    }
}

#[test]
fn wide_hardware_is_legal_but_unrepresentable_const_arguments_are_diagnosed() {
    let prefix = r#"
        fn wide(a:SInt<80>)->SInt<80>{a}
        const V:SInt<80> = 0-1
        const P:SInt<80> = 3
        const Small = wide(P)
        cell Top()->q:SInt<80>{q:=V}
    "#;
    let file = SourceParser::new(prefix).parse_file().unwrap();
    assert!(SemanticSession::new(&[file]).diagnostics().is_empty());
    for arg in ["V", "0-1", "-1"] {
        let source = format!("{prefix} const Bad=wide({arg})");
        let file = SourceParser::new(&source).parse_file().unwrap();
        let diagnostics = SemanticSession::new(&[file]).diagnostics();
        let [error] = diagnostics.as_slice() else {
            panic!("{source}\n{diagnostics:?}");
        };
        assert_eq!(error.code.as_deref(), Some("E_MIDDLE_TYPE_MISMATCH"));
        assert!(error.message.contains("64 bits"), "{error:?}");
        assert_eq!(error.span.start, source.rfind(arg).unwrap());
        assert_eq!(&source[error.span.start..error.span.end], arg);
    }
}
