use syl_sema::{SemanticSession, SemanticSourceFile};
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

#[test]
fn same_name_bundles_in_different_packages_are_distinguished_on_returns_and_arms() {
    use syl_span::SourceId;

    let library = "bundle Data { value: Bit }\nmap read() -> Data = Data { value: 0 }";
    let library = SourceParser::new_in(library, SourceId::new(0))
        .parse_file()
        .unwrap();
    for (body, code, message) in [
        (
            "read()",
            RETURN,
            "return type mismatch: expected app.Data, got lib.Data",
        ),
        (
            "select { flag => x, default => read() }",
            TYPE,
            "type mismatch: expected app.Data, got lib.Data",
        ),
    ] {
        let source = format!(
            "use lib.read\nbundle Data {{ value: Bit }}\nmap choose(flag: Bit, x: Data) -> Data = {body}"
        );
        let id = SourceId::new(1);
        let app = SourceParser::new_in(&source, id).parse_file().unwrap();
        let output = SemanticSession::new_sources(vec![
            SemanticSourceFile::new(vec!["lib".into()], &library),
            SemanticSourceFile::new(vec!["app".into()], &app),
        ])
        .diagnostics();
        assert_eq!(output.len(), 1, "{source}\n{output:?}");
        let span = last_span(&source, "read()");
        check_error(
            &output[0],
            code,
            message,
            Span::new_in(id, span.start, span.end),
        );
    }
}

#[test]
fn width_labels_keep_the_binding_that_was_actually_checked() {
    for (ty, expected, actual) in [
        ("UInt<W>", "UInt<app.wrong.W>", "UInt<app.W>"),
        (
            "Box<UInt<W>>",
            "app.Box<UInt<app.wrong.W>>",
            "app.Box<UInt<app.W>>",
        ),
    ] {
        let source = format!(
            "bundle Box<T> {{ data: T }}\nconst W: nat = 16\nmap bytes() -> {ty} = zero()\nmap wrong<W: nat>() -> {ty} = bytes()"
        );
        let app = SourceParser::new(&source).parse_file().unwrap();
        let output =
            SemanticSession::new_sources(vec![SemanticSourceFile::new(vec!["app".into()], &app)])
                .diagnostics();
        assert_eq!(output.len(), 1, "{source}\n{output:?}");
        check_error(
            &output[0],
            RETURN,
            &format!("return type mismatch: expected {expected}, got {actual}"),
            last_span(&source, "bytes()"),
        );
    }
}

#[test]
fn rejected_software_select_does_not_supply_a_return_type() {
    let source = "fn bad(s: bool, x: nat) -> bool { select { s => x, default => x } }";
    let output = diagnostics(source);
    assert_eq!(output.len(), 1, "{output:?}");
    assert_eq!(
        output[0].code.as_deref(),
        Some("E_MIDDLE_INVALID_ELAB_EXPR")
    );
}

#[test]
fn contextual_inference_does_not_blame_a_valid_literal_for_a_bad_block_tail() {
    let source = "fn choose(s: bool, x: bool) -> UInt<8> { match s { true => 1, false => { x } } }";
    let output = diagnostics(source);
    assert_eq!(output.len(), 1, "{output:?}");
    check_error(
        &output[0],
        RETURN,
        "return type mismatch: expected UInt<8>, got bool",
        last_span(source, "x"),
    );
}

#[test]
fn equal_offsets_in_distinct_unregistered_sources_do_not_hide_an_error() {
    // SourceParser::new has no SourceMap. Both 'a' references deliberately
    // have the same byte range and unknown SourceId.
    let first = "fn f(s: bool, a: nat) -> bool { match s { true => s, false =>   a } }";
    let second = "fn g(s: bool, a: nat) -> bool { match s { true => s, false => { a } } }";
    assert_eq!(last_span(first, "a"), last_span(second, "a"));
    let files = [first, second].map(|source| SourceParser::new(source).parse_file().unwrap());
    let output = SemanticSession::new(&files).diagnostics();
    assert_eq!(output.len(), 2, "{output:?}");
    assert_eq!(output[0].code.as_deref(), Some(TYPE));
    assert_eq!(output[1].code.as_deref(), Some(RETURN));
}

#[test]
fn equivalent_width_spellings_do_not_repeat_nested_hardware_errors() {
    for (body, code, bad) in [
        (
            "select { s => 256, default => b }",
            "E_MIDDLE_LITERAL_OUT_OF_RANGE",
            "256",
        ),
        (
            "select { s => x, default => match s { 0 => b, _ => y } }",
            TYPE,
            "y",
        ),
    ] {
        let source = format!(
            "const W: nat = 8\nmap choose(s: Bit, x: UInt<8>, b: UInt<W>, y: UInt<16>) -> UInt<8> = {body}"
        );
        let output = diagnostics(&source);
        assert_eq!(output.len(), 1, "{source}\n{output:?}");
        assert_eq!(output[0].code.as_deref(), Some(code));
        assert_eq!(output[0].span, last_span(&source, bad));
        assert!(output[0].message.contains("UInt<W>"));
    }
}

#[test]
fn returned_match_blocks_are_checked_at_their_values_in_either_arm_order() {
    for arms in [
        "true => 1, false => ({ bad })",
        "true => { let n = 0\nbad }, false => 1",
        "true => match s { true => 1, false => { bad } }, false => 1",
    ] {
        for prefix in ["", "return "] {
            let source =
                format!("fn f(s: bool, bad: bool) -> UInt<8> {{ {prefix}(match s {{ {arms} }}) }}");
            let output = diagnostics(&source);
            assert_eq!(output.len(), 1, "{source}\n{output:?}");
            check_error(
                &output[0],
                RETURN,
                "return type mismatch: expected UInt<8>, got bool",
                last_span(&source, "bad"),
            );
            assert_eq!(output[0].related[0].span, last_span(&source, "UInt<8>"));
        }
    }
}

#[test]
fn block_returns_do_not_mask_sibling_or_argument_errors() {
    let source = "fn f(s: bool, left: nat, right: nat) -> bool { match s { true => { left }, false => { right } } }";
    let output = diagnostics(source);
    assert_eq!(output.len(), 2, "{output:?}");
    for (error, name) in output.iter().zip(["left", "right"]) {
        check_error(
            error,
            RETURN,
            "return type mismatch: expected bool, got nat",
            last_span(source, name),
        );
    }
    let source = "fn count(n: nat) -> nat { n }\nfn f(s: bool) -> nat { match s { true => { count(true) }, false => 1 } }";
    let output = diagnostics(source);
    assert_eq!(output.len(), 1, "{output:?}");
    check_error(
        &output[0],
        TYPE,
        "type mismatch: expected nat, got bool",
        last_span(source, "true"),
    );
}

#[test]
fn non_return_matches_still_check_block_arms_against_their_peers() {
    let value = "match s { true => s, false => { 2 } }";
    for body in [
        format!("let v = {value}\ns"),
        format!("id({value})"),
        format!("not ({value})"),
        format!("match s {{ true => {{ let v = {value}\ns }}, false => s }}"),
    ] {
        let source = format!("fn id(x: bool) -> bool {{ x }}\nfn f(s: bool) -> bool {{ {body} }}");
        let output = diagnostics(&source);
        assert_eq!(output.len(), 1, "{source}\n{output:?}");
        check_error(
            &output[0],
            TYPE,
            "type mismatch: expected bool, got nat",
            last_span(&source, "{ 2 }"),
        );
    }
}
