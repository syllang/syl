use syl_sema::{SemanticSession, StageOutput, TirAnalysis};
use syl_syntax::SourceParser;

fn check(source: &str) -> StageOutput<TirAnalysis> {
    let file = SourceParser::new(source).parse_file().expect(source);
    SemanticSession::new(&[file])
        .resolve_hir()
        .expect(source)
        .check_tir_partial()
}

fn rejects(source: &str, code: &str) {
    let result = check(source);
    assert!(
        result
            .diagnostics()
            .iter()
            .any(|error| error.code.as_deref() == Some(code)),
        "{source}\n{:?}",
        result.diagnostics()
    );
}

#[test]
fn natural_call_arguments_are_checked_even_if_the_parameter_is_unused() {
    for call in ["count(X)", "count(n:X)"] {
        for usage in [
            "const W:nat=CALL",
            "cell T(){const W:nat=CALL}",
            "cell T<W:nat=CALL>(){}",
            "cell T(){for i in 0..CALL {}}",
            "fn outer()->nat{return CALL}",
        ] {
            let source = format!(
                "fn count(n:nat)->nat{{return 1}} {}",
                usage.replace("CALL", call)
            );
            for value in [
                "-1",
                "18446744073709551616",
                "2<<63",
                "18446744073709551615+1",
            ] {
                let src = source.replace('X', value);
                let result = check(&src);
                assert!(
                    result
                        .diagnostics()
                        .iter()
                        .any(|d| d.message.contains("64-bit nat")
                            && &src[d.span.start..d.span.end] == value),
                    "{src}\n{:?}",
                    result.diagnostics()
                );
            }
            for value in ["1-3", "0xffff_ffff_ffff_ffff", "-0"] {
                accepts(&source.replace('X', value));
            }
        }
    }
}

#[test]
fn failed_natural_calls_point_to_the_call_and_the_operation() {
    for (body, argument, code) in [
        (
            "n+1",
            "0xffff_ffff_ffff_ffff",
            "E_MIDDLE_INVALID_CONST_BINARY",
        ),
        (
            "n<<1",
            "0x8000_0000_0000_0000",
            "E_MIDDLE_INVALID_CONST_BINARY",
        ),
        ("1/(n-3)", "1", "E_MIDDLE_INVALID_CONST_BINARY"),
        ("-n", "1", "E_MIDDLE_INVALID_CONST_UNARY"),
    ] {
        for ty in ["nat", "UInt<8>", "SInt<8>"] {
            let call = format!("f({argument})");
            let src = format!("fn f(n:nat)->nat{{return {body}}} const K:{ty} = {call}");
            let result = check(&src);
            let [error] = result.diagnostics() else {
                panic!("{src}\n{:?}", result.diagnostics());
            };
            assert_eq!(error.code.as_deref(), Some(code), "{src}");
            assert_eq!(&src[error.span.start..error.span.end], call);
            let origin = error.related[0].span;
            assert_eq!(&src[origin.start..origin.end], body);
        }
    }
    accepts("fn f(n:nat)->nat{return -n} const K:nat=f(1-3)");
    accepts("fn f(n:nat)->nat{return 1/n} const K:nat=select{true=>7,default=>f(0)}");
    for argument in ["true", "2<<63", "f(-1)"] {
        let src = format!("fn f(n:nat)->nat{{return n+1}} const K:nat=f({argument})");
        let result = check(&src);
        assert_eq!(
            result.diagnostics().len(),
            1,
            "{src}\n{:?}",
            result.diagnostics()
        );
        assert_eq!(
            result.diagnostics()[0].code.as_deref(),
            Some("E_MIDDLE_TYPE_MISMATCH")
        );
    }
}

#[test]
fn elaboration_checks_nested_initializers_before_folding() {
    for body in [
        "if read(C { n: true }) == 0 {}",
        "for i in read(C { n: true })..2 {}",
        "for i in 0..read(C { n: true }) {}",
        "var i: nat = read(C { n: true })",
        "var i: nat = 1 i = read(C { n: true })",
    ] {
        rejects(
            &format!("struct C {{ n: nat }} fn read(c: C) -> nat {{ 1 }} cell Get() {{ {body} }}"),
            "E_MIDDLE_TYPE_MISMATCH",
        );
    }
}

fn accepts(source: &str) {
    let result = check(source);
    assert!(
        result.diagnostics().is_empty(),
        "{source}\n{:?}",
        result.diagnostics()
    );
}

#[test]
fn reports_the_argument_even_when_the_callee_ignores_it() {
    for body in ["return n", "return 4"] {
        for usage in [
            "const W: nat = count(true) cell Get(y: out UInt<W>) { y := 0 }",
            "const W = count(count(true))",
            "cell Get() { const W = count(n: true) }",
            "cell Get<N: nat = count(true)>() {}",
            "cell Get() { for i in 0..count(true) {} }",
            "fn run() -> nat { count(true) }",
        ] {
            let source = format!("fn count(n: nat) -> nat {{ {body} }} {usage}");
            let result = check(&source);
            let [diagnostic] = result.diagnostics() else {
                panic!("{source}\n{:?}", result.diagnostics());
            };
            assert_eq!(diagnostic.code.as_deref(), Some("E_MIDDLE_TYPE_MISMATCH"));
            assert!(
                diagnostic.message.contains("expected nat, got bool"),
                "{diagnostic:?}"
            );
            assert_eq!(&source[diagnostic.span.start..diagnostic.span.end], "true");
        }
    }
}

#[test]
fn checks_labels_arity_and_void_actuals_before_evaluation() {
    for (args, code) in [
        ("", "E_MIDDLE_MISSING_ARGUMENT"),
        ("noop()", "E_MIDDLE_TYPE_MISMATCH"),
        ("unknown: 1", "E_MIDDLE_UNKNOWN_PARAMETER"),
        ("n: 1, n: 2", "E_MIDDLE_DUPLICATE_ARGUMENT"),
        ("1, 2", "E_MIDDLE_TOO_MANY_POSITIONAL_ARGS"),
    ] {
        rejects(
            &format!("fn noop() {{}} fn f(n: nat) -> nat {{ 1 }} const W = f({args})"),
            code,
        );
    }
}

#[test]
fn distinguishes_scalar_and_hardware_types_including_generic_arguments() {
    for source in [
        "fn f(b: bool) -> bool { b } cell G<N: nat>() { if f(N) {} }",
        "fn f(n: nat) -> nat { n } cell G<B: bool>() { const W = f(B) }",
        "fn f(b: bool) -> bool { b } const K: Bit = 1 const V = f(K)",
        "fn f(n: nat) -> nat { 4 } const K: UInt<4> = 1 const V = f(K)",
        "fn f(n: UInt<8>) -> nat { 4 } const K: UInt<7> = 1 const V = f(K)",
        "struct Box<T> { x: T } fn f(b: Box<nat>) -> nat { 4 } const V = f(Box<bool> { x: true })",
        "struct S { x: nat } fn get(this s: S, n: nat) -> nat { n } const V = S { x: 1 }.get(true)",
        "struct S { x: nat } fn get(this s: S) -> nat { s.x } fn make(n: nat) -> S { S { x: 4 } } const V = make(true).get()",
    ] {
        rejects(source, "E_MIDDLE_TYPE_MISMATCH");
    }
    rejects(
        "fn f(n: UInt<4>) -> nat { 4 } const K = f(16)",
        "E_MIDDLE_LITERAL_OUT_OF_RANGE",
    );
    accepts(
        "fn f(x: UInt<8>) -> UInt<8> { x } const K: UInt<8> = 3 const X = f(K) const Y = f(255)",
    );
    accepts(
        "struct Box<T> { x: T } fn f(b: Box<nat>) -> nat { b.x } const V = f(Box<nat> { x: 4 })",
    );
    accepts(
        "fn take(n: nat, b: bool) -> nat { n } const W = take(C, B) const C = X const X = 4 const B = true cell Get<N: nat, F: bool>() { const K = take(N, F) const J = take(N, N == 1) }",
    );
}

#[test]
fn constants_use_formal_order_for_width_evaluation() {
    for args in ["3, true", "n: 3, b: true", "b: true, n: 3", "b: true, 3"] {
        accepts(&format!(
            "fn f(n: nat, b: bool) -> nat {{ n }} const W: nat = f({args})
             cell Get(x: in UInt<W>, y: out UInt<3>) {{ y := x }}"
        ));
    }
    accepts(
        "struct S { x: nat }
         fn get(this s: S, n: nat, b: bool) -> nat { s.x + n }
         fn run(s: S) -> nat { s.get(b: true, n: 3) }
         const W: nat = run(S { x: 2 })
         cell Get(x: in UInt<W>, y: out UInt<5>) { y := x }",
    );
}

#[test]
fn forward_aliases_keep_the_initializer_type_and_break_cycles() {
    for expr in [
        "is_pow2(8)",
        "not false",
        "match true { true => false, false => true }",
        "select { true => true, default => false }",
        "flag(true)",
        "S { b: true }.test()",
    ] {
        let declarations = format!(
            "struct S {{ b: bool }} fn test(this s: S) -> bool {{ s.b }}
             fn flag(b: bool) -> bool {{ b }} const B = ALIAS const ALIAS = {expr}"
        );
        rejects(
            &format!("fn f(n: nat) -> nat {{ 1 }} const W = f(B) {declarations}"),
            "E_MIDDLE_TYPE_MISMATCH",
        );
        accepts(&format!("const V = flag(B) {declarations}"));
    }
    accepts(
        "fn f(n: nat) -> nat { n } const W = f(ALIAS) const ALIAS = clog2(8)
         cell Get(x: in UInt<W>, y: out UInt<3>) { y := x }",
    );
    rejects(
        "fn f(n: nat) -> nat { n } const W = f(A) const A = is_pow2(B) const B = A",
        "E_MIDDLE_CONST_CYCLE",
    );
}

#[test]
fn checks_block_arguments_and_void_constant_initializers() {
    for value in [
        "f({ true })",
        "f({ let flag = true flag })",
        "{ f(true) }",
        "{ let x = f(true) 4 }",
        "noop()",
        "f(noop())",
    ] {
        let source = format!("fn noop() {{}} fn f(n: nat) -> nat {{ 4 }} const V = {value}");
        let result = check(&source);
        let [error] = result.diagnostics() else {
            panic!("{source}\n{:?}", result.diagnostics());
        };
        assert_eq!(error.code.as_deref(), Some("E_MIDDLE_TYPE_MISMATCH"));
    }
    accepts("fn f(n: nat) -> nat { n } const W = f({ let x = 3 x })");
    accepts("fn f(n: nat) -> nat { n } cell G() { const K = f({ let x = 3 x }) }");
}
