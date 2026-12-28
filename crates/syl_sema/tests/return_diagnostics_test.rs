use syl_sema::SemanticSession;
use syl_span::{Diagnostic, Span};
use syl_syntax::SourceParser;

const TYPE: &str = "E_MIDDLE_TYPE_MISMATCH";
const RETURN: &str = "E_MIDDLE_RETURN_TYPE_MISMATCH";

fn diagnostics(source: &str) -> Vec<Diagnostic> {
    let ast = SourceParser::new(source).parse_file().expect(source);
    SemanticSession::new(&[ast]).diagnostics()
}

fn last_span(source: &str, piece: &str) -> Span {
    let start = source.rfind(piece).unwrap();
    Span::new(start, start + piece.len())
}

fn check_error(error: &Diagnostic, code: &str, message: &str, span: Span) {
    assert_eq!(error.code.as_deref(), Some(code), "{error:?}");
    assert_eq!(error.message, message);
    assert_eq!(error.span, span);
}

#[test]
fn inconsistent_arms_only_report_the_conflicting_value_when_the_inferred_type_matches() {
    for body in [
        "select priority { enable => b, default => a, }",
        "(match enable { 0 => b, _ => (a) })",
        "select priority { enable => b, default => match enable { 0 => b, _ => a } }",
        "match enable { 0 => select { enable => b, default => a }, _ => 0 }",
    ] {
        let source =
            format!("map choose(enable: Bit, a: UInt<8>, b: UInt<16>) -> UInt<16> = {body}");
        let output = diagnostics(&source);
        assert_eq!(output.len(), 1, "{source}\n{output:?}");
        check_error(
            &output[0],
            TYPE,
            "type mismatch: expected UInt<16>, got UInt<8>",
            last_span(&source, "a"),
        );
    }
}

#[test]
fn an_independent_return_mismatch_survives_arm_errors() {
    for body in [
        "select priority { enable => a, default => b }",
        "match enable { 0 => a, _ => b }",
    ] {
        let source =
            format!("map choose(enable: Bit, a: UInt<8>, b: UInt<16>) -> UInt<32> = {body}");
        let output = diagnostics(&source);
        assert_eq!(output.len(), 2, "{source}\n{output:?}");
        check_error(
            &output[0],
            TYPE,
            "type mismatch: expected UInt<8>, got UInt<16>",
            last_span(&source, "b"),
        );
        check_error(
            &output[1],
            RETURN,
            "return type mismatch: expected UInt<32>, got UInt<8>",
            last_span(&source, body),
        );
        assert_eq!(output[1].related[0].span, last_span(&source, "UInt<32>"));
    }
}

#[test]
fn ordinary_and_consistent_branch_results_keep_the_return_span() {
    for body in [
        "x",
        "(x)",
        "select { s => 0, default => x }",
        "match s { 0 => x, _ => x }",
    ] {
        let source = format!("map wrong(s: Bit, x: UInt<8>) -> UInt<16> = {body}");
        let output = diagnostics(&source);
        assert_eq!(output.len(), 1, "{source}\n{output:?}");
        check_error(
            &output[0],
            RETURN,
            "return type mismatch: expected UInt<16>, got UInt<8>",
            last_span(&source, body),
        );
        assert_eq!(output[0].related[0].span, last_span(&source, "UInt<16>"));
    }
}

#[test]
fn equivalent_widths_and_contextual_literals_keep_their_own_diagnostics() {
    let source = "const W: nat = 16\nmap choose(s: Bit, a: UInt<8>, b: UInt<W>) -> UInt<16> = select { s => b, default => a }";
    let output = diagnostics(source);
    assert_eq!(output.len(), 1, "{output:?}");
    check_error(
        &output[0],
        TYPE,
        "type mismatch: expected UInt<W>, got UInt<8>",
        last_span(source, "a"),
    );

    let source = "map choose(s: Bit, a: UInt<8>) -> UInt<8> = select { s => 256, default => a }";
    let output = diagnostics(source);
    assert_eq!(output.len(), 1, "{output:?}");
    assert_eq!(
        output[0].code.as_deref(),
        Some("E_MIDDLE_LITERAL_OUT_OF_RANGE")
    );
    assert_eq!(output[0].span, last_span(source, "256"));
}

#[test]
fn software_matches_retain_void_and_block_tail_errors() {
    let source =
        "fn choose(s: bool, a: nat, b: bool) -> bool { match s { true => b, false => a } }";
    let output = diagnostics(source);
    assert_eq!(output.len(), 1, "{output:?}");
    check_error(
        &output[0],
        TYPE,
        "type mismatch: expected bool, got nat",
        last_span(source, "a"),
    );
    for (bad, offending, actual) in [("no_value()", "no_value()", "void"), ("{ 2 }", "2", "nat")] {
        let source = format!(
            "fn no_value() {{}}\nfn choose(s: bool) -> bool {{ match s {{ true => s, false => {bad} }} }}"
        );
        let output = diagnostics(&source);
        assert_eq!(output.len(), 1, "{source}\n{output:?}");
        check_error(
            &output[0],
            RETURN,
            &format!("return type mismatch: expected bool, got {actual}"),
            last_span(&source, offending),
        );
    }
}

#[test]
fn explicit_void_returns_explain_the_invalid_expression() {
    let source = "fn noop() {}\nfn bad() { return noop() }";
    let output = diagnostics(source);
    assert_eq!(output.len(), 1, "{output:?}");
    check_error(
        &output[0],
        RETURN,
        "return type mismatch: expected a bare return, got a void expression",
        last_span(source, "noop()"),
    );
}

#[test]
fn incompatible_inference_retains_its_error_even_if_a_later_arm_matches() {
    let body = "select priority { enable => a, default => b }";
    let source = format!("map choose(enable: Bit, a: UInt<8>, b: UInt<16>) -> UInt<16> = {body}");
    let output = diagnostics(&source);
    assert_eq!(output.len(), 2, "{source}\n{output:?}");
    check_error(
        &output[1],
        RETURN,
        "return type mismatch: expected UInt<16>, got UInt<8>",
        last_span(&source, body),
    );
    assert_eq!(output[1].related[0].span, last_span(&source, "UInt<16>"));
}

#[test]
fn grouped_and_multiple_errors_remain_local() {
    let source =
        "fn choose(s: bool, a: nat, b: bool) -> bool { match s { true => b, false => (a) } }";
    let output = diagnostics(source);
    assert_eq!(output.len(), 1, "{output:?}");
    assert_eq!(output[0].code.as_deref(), Some(TYPE));

    let source = "map choose(s: Bit, b: UInt<16>, x: UInt<8>, y: Bit) -> UInt<16> = select priority { s => b, s => x, default => y }";
    let output = diagnostics(source);
    assert_eq!(output.len(), 2, "{output:?}");
    check_error(
        &output[0],
        TYPE,
        "type mismatch: expected UInt<16>, got UInt<8>",
        last_span(source, "x"),
    );
    check_error(
        &output[1],
        TYPE,
        "type mismatch: expected UInt<16>, got Bit",
        last_span(source, "y"),
    );
}
