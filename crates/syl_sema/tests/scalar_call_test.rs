use syl_sema::SemanticSession;
use syl_sema::ir::const_mir::{ConstEvalEnv, ConstMirBuilder, ConstValue};
use syl_syntax::SourceParser;

fn assert_const_values(source: &str, expected: impl Fn(&str) -> ConstValue) {
    let file = SourceParser::new(source).parse_file().unwrap();
    let files = [file];
    let session = SemanticSession::new(&files);
    let checked = session.check();
    assert!(
        checked.diagnostics().is_empty(),
        "{source} {:?}",
        checked.diagnostics()
    );
    let tir = checked.tir().unwrap().design();
    let builder = ConstMirBuilder::new(tir);
    let program = builder.build().unwrap();
    let mut evaluator = program.evaluator();
    for (&def, item) in tir.hir().consts() {
        let lowered = builder.lower_const_expr(def, &item.value);
        let mut env = ConstEvalEnv::with_owner(Some(def));
        let actual = evaluator.expr_value(&lowered, &mut env).unwrap();
        assert_eq!(actual, expected(&item.name), "{} in {source}", item.name);
    }
}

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
    assert_const_values(source, |name| match name {
        "S" | "A" | "X" | "Y" | "D" | "C" => ConstValue::Nat(254),
        "P" | "T" => ConstValue::Bool(false),
        "Q" | "R" => ConstValue::Bool(true),
        "N" | "M" | "B" | "Wrapped" => ConstValue::Nat(0),
        "Raw" => ConstValue::Nat(128),
        "U" => ConstValue::Nat(255),
        "One" => ConstValue::Nat(1),
        "Two" => ConstValue::Nat(2),
        _ => panic!("unexpected constant {name}"),
    });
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
fn signed_wide_arguments_preserve_the_complete_word() {
    let prefix = r#"
        fn wide(a:SInt<80>)->SInt<80>{a}
        const V:SInt<80> = 0-1
        const P:SInt<80> = 3
        const Small = wide(P)
        cell Top()->q:SInt<80>{q:=V}
    "#;
    for arg in ["V", "0-1", "-1"] {
        let source = format!("{prefix} const Result=wide({arg})");
        let files = [SourceParser::new(&source).parse_file().unwrap()];
        let session = SemanticSession::new(&files);
        let checked = session.check();
        assert!(
            checked.diagnostics().is_empty(),
            "{source} {:?}",
            checked.diagnostics()
        );
        let tir = checked.tir().unwrap().design();
        let builder = ConstMirBuilder::new(tir);
        let program = builder.build().unwrap();
        let mut evaluator = program.evaluator();
        for (&def, item) in tir.hir().consts() {
            let expr = builder.lower_const_expr(def, &item.value);
            let mut env = ConstEvalEnv::with_owner(Some(def));
            let ConstValue::Word(word) = evaluator.expr_value(&expr, &mut env).unwrap() else {
                panic!("expected a complete word for {}", item.name);
            };
            assert!(word.is_signed());
            assert_eq!(word.width(), 80);
            let bits = match item.name.as_str() {
                "Small" | "P" => [3, 0],
                "V" | "Result" => [u64::MAX, 0xffff],
                _ => panic!("unexpected constant {}", item.name),
            };
            assert_eq!(word.limbs(), &bits);
        }
    }
}

#[test]
fn known_conditional_arguments_preserve_literal_and_identifier_domains() {
    let source = r#"
        fn keep(x:SInt<8>)->SInt<8>{x}
        fn same(a:SInt<8>,b:SInt<8>)->bool{a==b}
        const N:nat = 1-3
        const S:SInt<8> = 1-3
        const Pick:SInt<8> = match same(S,0) { true=>7, false=>(1-3) }
        const Exact:SInt<8> = match 2 { 2=>Pick, _=>0 }
        const Natural:SInt<8> = match 3 { 2=>7, _=>(N) }
        const Default:SInt<8> = select { default=>1-3, false=>7 }
        const Nested:SInt<8> = select priority {
            true=>match false { true=>5, false=>S }, true=>7, default=>0
        }
        const Unique:SInt<8> = select unique { false=>3, true=>1-3, default=>0 }
        const A = keep(Exact)
        const B = keep(Natural)
        const C = keep(Default)
        const D = keep(Nested)
        const E = keep(Unique)
        const F = keep(match true { true=>1-3, false=>7 })
        const G = keep(select { true=>N, default=>7 })
        const U:UInt<8> = 255
        const Wrapped:UInt<8> = match true { true=>(U+1)/2, false=>7 }
    "#;
    assert_const_values(source, |name| {
        ConstValue::Nat(match name {
            "N" | "Natural" | "B" | "G" | "Wrapped" => 0,
            "U" => 255,
            _ => 254,
        })
    });
}

#[test]
fn conditional_words_select_the_checked_branch_in_global_and_local_calls() {
    let prefix = "fn same(a:SInt<8>,b:SInt<8>)->bool{a==b}";
    for expr in [
        "match Flag {true=>1-3,false=>7}",
        "match 2 {1=>7,_=>1-3}",
        "select priority {On=>1-3,default=>7}",
        "select unique {Off=>7,default=>1-3}",
    ] {
        let constants = format!(
            "const Flag:bool=true const On:Bit=1 const Off:Bit=0 \
             const X:SInt<8>={expr} const P:bool=same(X,-2)"
        );
        for (global, local) in [(constants.as_str(), ""), ("", constants.as_str())] {
            for (yes, no) in [(1, 257), (257, 1)] {
                let source = format!(
                    "{prefix} {global} cell Top()->q:UInt<8>{{{local} if P{{q:={yes}}}else{{q:={no}}}}}"
                );
                let file = SourceParser::new(&source).parse_file().unwrap();
                let diagnostics = SemanticSession::new(&[file]).diagnostics();
                if yes == 1 {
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
}

#[test]
fn static_checks_match_signed_keys_and_leave_unique_overlap_in_hardware() {
    let prefix = "const S:SInt<8>=1-3";
    for (zero, fallback) in [("1/0", "7"), ("7", "1/0")] {
        let source = format!("{prefix} const N:nat=match S{{0=>{zero},_=>{fallback}}}");
        let file = SourceParser::new(&source).parse_file().unwrap();
        let diagnostics = SemanticSession::new(&[file]).diagnostics();
        if fallback == "7" {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        } else {
            let [error] = diagnostics.as_slice() else {
                panic!("{diagnostics:?}");
            };
            assert_eq!(error.code.as_deref(), Some("E_MIDDLE_INVALID_CONST_BINARY"));
            assert_eq!(error.span.start, source.rfind('0').unwrap());
        }
    }
    let source = "const X:SInt<8>=select unique{true=>1-3,true=>7,default=>0}";
    let files = [SourceParser::new(source).parse_file().unwrap()];
    let session = SemanticSession::new(&files);
    let checked = session.check();
    let tir = checked.tir().unwrap().design();
    let (&owner, item) = tir.hir().consts().iter().next().unwrap();
    let builder = ConstMirBuilder::new(tir);
    let lowered = builder.lower_const_expr(owner, &item.value);
    let mut env = ConstEvalEnv::with_owner(Some(owner));
    assert!(
        builder
            .build()
            .unwrap()
            .evaluator()
            .expr_value(&lowered, &mut env)
            .is_err()
    );
}

#[test]
fn negative_patterns_use_the_declared_signed_width() {
    for width in [1, 2, 8, 16, 32, 64] {
        let magnitude = 1_u64 << (width - 1);
        let source = format!(
            "fn keep(x:SInt<8>)->SInt<8>{{x}} \
             const K:SInt<{width}>=0-{magnitude} \
             const X:SInt<8>=match (K){{0=>7,-{magnitude}=>1-3,_=>4}} \
             const Y=keep(X) \
             const Z:nat=match K{{-{magnitude}=>7,_=>1/0}}"
        );
        assert_const_values(&source, |name| {
            ConstValue::Nat(match name {
                "K" => magnitude,
                "Z" => 7,
                _ => 254,
            })
        });
    }
    for ty in ["SInt<8>", "UInt<8>"] {
        let source = format!("const K:{ty}=1 const X=match K{{-129=>7,_=>0}}");
        let file = SourceParser::new(&source).parse_file().unwrap();
        let diagnostics = SemanticSession::new(&[file]).diagnostics();
        let [error] = diagnostics.as_slice() else {
            panic!("{diagnostics:?}")
        };
        assert_eq!(&source[error.span.start..error.span.end], "-129");
    }
}

#[test]
fn overlapping_unique_guards_are_diagnosed_only_when_a_call_needs_the_word() {
    let function = "fn keep(x:SInt<8>)->SInt<8>{x}";
    let constants = "const On:Bit=1 const Other:Bit=1 \
        const X:SInt<8>=select unique{On=>1-3,Other=>7,default=>0} const Alias=(X)";
    for (global, local) in [(constants, ""), ("", constants)] {
        for call in ["keep(Alias)", "keep(keep(Alias))"] {
            let source =
                format!("{function} {global} cell Top()->q:SInt<8>{{{local} const Y={call} q:=Y}}");
            let file = SourceParser::new(&source).parse_file().unwrap();
            let diagnostics = SemanticSession::new(&[file]).diagnostics();
            let [error] = diagnostics.as_slice() else {
                panic!("{source} {diagnostics:?}");
            };
            assert_eq!(error.code.as_deref(), Some("E_MIDDLE_TYPE_MISMATCH"));
            assert!(
                error
                    .message
                    .contains("overlapping guards in select unique")
            );
            assert_eq!(error.span.start, source.rfind("Alias").unwrap());
            assert_eq!(error.related[0].span.start, source.find("Other=>").unwrap());
        }
        let source = format!("{function} {global} cell Top()->q:SInt<8>{{{local} q:=Alias}}");
        let file = SourceParser::new(&source).parse_file().unwrap();
        let diagnostics = SemanticSession::new(&[file]).diagnostics();
        assert!(diagnostics.is_empty(), "{source} {diagnostics:?}");
    }
    let source = format!("{function} const Y=keep(select unique{{true=>1-3,true=>7,default=>0}})");
    let file = SourceParser::new(&source).parse_file().unwrap();
    let diagnostics = SemanticSession::new(&[file]).diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(
        diagnostics[0].related[0].span.start,
        source.rfind("true").unwrap()
    );
}

#[test]
fn overlap_in_composed_calls_obeys_selection_scope_and_short_circuiting() {
    let prefix = "fn keep(x:SInt<8>)->SInt<8>{x} fn same(x:SInt<8>)->bool{x==x} \
         const X:SInt<8>=select unique{true=>1-3,true=>7,default=>4} const Alias=X";
    for expr in [
        "keep(Alias)+1",
        "keep(Alias+1)",
        "keep(match true{true=>Alias,false=>7})",
        "keep(select priority{true=>Alias,default=>7})",
        "match 2{0=>7,_=>keep(Alias)}",
        "select priority{false=>7,default=>keep(Alias)}",
        "true && same(Alias)",
        "false || same(Alias)",
    ] {
        let source = format!("{prefix} const Y={expr}");
        let file = SourceParser::new(&source).parse_file().unwrap();
        let diagnostics = SemanticSession::new(&[file]).diagnostics();
        let [error] = diagnostics.as_slice() else {
            panic!("{source} {diagnostics:?}");
        };
        assert!(
            error
                .message
                .contains("overlapping guards in select unique"),
            "{error:?}"
        );
        assert_eq!(error.related[0].span.start, source.find("true=>7").unwrap());
    }
    for suffix in [
        "const Y=false && same(Alias)",
        "const Y=true || same(Alias)",
        "const Y=keep(match false{true=>Alias,false=>7})",
        "const Y=match 2{0=>keep(Alias),_=>7}",
        "const Y=select priority{true=>7,true=>keep(Alias),default=>keep(Alias)}",
        "cell T<Flag:bool>()->q:SInt<8>{const Y=match Flag{true=>keep(Alias),false=>7} q:=Y}",
        "cell T<Flag:bool>()->q:Bit{const Y:bool=Flag && same(Alias) q:=0}",
        "cell T()->q:SInt<8>{const Alias:SInt<8>=3 const Y=keep(Alias+1) q:=Y}",
        "cell T(data:in Bit)->q:SInt<8>{q:=select{data=>Alias,default=>7}}",
    ] {
        let source = format!("{prefix} {suffix}");
        let file = SourceParser::new(&source).parse_file().unwrap();
        let diagnostics = SemanticSession::new(&[file]).diagnostics();
        assert!(diagnostics.is_empty(), "{source} {diagnostics:?}");
    }
}
