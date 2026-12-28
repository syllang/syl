use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

fn diagnostics(source: &str) -> Vec<syl_span::Diagnostic> {
    let file = SourceParser::new(source).parse_file().expect(source);
    SemanticSession::new(&[file])
        .resolve_hir()
        .expect(source)
        .check_tir_partial()
        .diagnostics()
        .to_vec()
}

#[test]
fn checks_initializer_blocks_including_unselected_tails_and_locals() {
    for value in [
        "{ C { n: true } }",
        "{ { C { n: true } } }",
        "{ let b = true C { n: b } }",
        "{ let unused = C { n: true } C { n: 1 } }",
        "{ var unused: C = C { n: true } C { n: 1 } }",
        "{ const BAD: C = C { n: true } C { n: 1 } }",
        "{ if false { let bad = C { n: true } } C { n: 1 } }",
        "{ for i in 0..1 { let bad = C { n: true } } C { n: 1 } }",
        "match true { true => C { n: 1 }, false => { C { n: true } } }",
        "select { true => C { n: 1 }, default => { C { n: true } } }",
    ] {
        let source = format!("struct C {{ n: nat }} const K: C = {value}");
        let errors = diagnostics(&source);
        let [error] = errors.as_slice() else {
            panic!("{source}\n{errors:?}");
        };
        assert_eq!(error.code.as_deref(), Some("E_MIDDLE_TYPE_MISMATCH"));
        assert!(
            error.message.contains("expected nat, got bool"),
            "{error:?}"
        );
    }
}

#[test]
fn keeps_valid_block_bindings_scoped_and_tail_values_contextual() {
    for source in [
        "struct C { n: nat } const K = { let n = 1 C { n: n } }",
        "cell Get() { const K = { let n = 1 n } const L = { let n = true n } }",
        "const K: UInt<8> = { select { true => 3, default => 4 } }",
        "const K: UInt<8> = { zero<UInt<8>>() }",
    ] {
        let errors = diagnostics(source);
        assert!(errors.is_empty(), "{source}\n{errors:?}");
    }
}

#[test]
fn checks_hardware_literal_range_at_the_block_tail() {
    let errors = diagnostics("const K: UInt<8> = { 256 }");
    assert_eq!(
        errors[0].code.as_deref(),
        Some("E_MIDDLE_LITERAL_OUT_OF_RANGE")
    );
}

#[test]
fn rejects_hardware_generators_only_in_constant_value_positions() {
    for value in [
        "place Child()",
        "inplace Child()",
        "for i in 0..1 { 1 }",
        "match true { true => 1, false => inplace Child() }",
        "select { true => 1, default => for i in 0..1 { 1 } }",
    ] {
        let source = format!("cell Child() -> y: Bit {{ y := 1 }} const K = {value}");
        let errors = diagnostics(&source);
        assert!(
            errors
                .iter()
                .any(|error| error.code.as_deref() == Some("E_MIDDLE_INVALID_ELAB_EXPR")),
            "{source}\n{errors:?}"
        );
    }
    let errors = diagnostics(
        "cell Child() -> y: Bit { y := 1 }
         cell Top() {
             let single = inplace Child()
             let copies = for i in 0..2 { inplace Child() }
             var n: nat = 0
             for i in 0..2 { n = n + i }
             if false { compile_error(\"unreachable\") }
         }",
    );
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn visits_nested_initializers_in_unselected_compile_error_messages() {
    let errors = diagnostics(
        "struct C { n: nat } fn read(c: C) -> nat { c.n }
         const V = match true { true => 1, false => compile_error(read(C { n: false })) }",
    );
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("expected nat, got bool")),
        "{errors:?}"
    );
}
