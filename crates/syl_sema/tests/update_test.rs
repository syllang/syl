use syl_sema::{SemanticOutput, SemanticSession};
use syl_syntax::SourceParser;

const ROW: &str = "bundle Flags { valid: Bit, cause: UInt<4> }
bundle Row { flags: Flags, done: Bit, done_next: Bit }";

fn check(source: &str) -> SemanticOutput {
    let ast = SourceParser::new(source).parse_file().expect(source);
    SemanticSession::new(&[ast]).check()
}

#[test]
fn update_checks_disjoint_paths_in_maps_and_cells() {
    for (edits, code, highlight, related) in [
        (
            "done: 1, done: 0",
            "DUPLICATE_AGGREGATE_FIELD",
            "done",
            "done",
        ),
        (
            "flags: r.flags, flags.valid: 0",
            "DUPLICATE_AGGREGATE_FIELD",
            "flags.valid",
            "flags",
        ),
        (
            "flags.valid: 0, flags: r.flags",
            "DUPLICATE_AGGREGATE_FIELD",
            "flags",
            "flags.valid",
        ),
        (
            "flags . bad: 0",
            "UNKNOWN_AGGREGATE_FIELD",
            "bad",
            "flags: Flags",
        ),
        (
            "flags.cause: r.done",
            "TYPE_MISMATCH",
            "r.done",
            "cause: UInt<4>",
        ),
        (
            "flags.cause: 16",
            "LITERAL_OUT_OF_RANGE",
            "16",
            "cause: UInt<4>",
        ),
        (
            "done.valid: 0",
            "UNKNOWN_AGGREGATE_FIELD",
            "valid",
            "done: Bit",
        ),
    ] {
        for body in [
            format!("map f(r: Row) -> Row = update(r, {edits})"),
            format!("cell T(r: in Row) -> out_row: Row {{ out_row := update(r, {edits}) }}"),
        ] {
            let src = format!("{ROW}\n{body}");
            let output = check(&src);
            let [d] = output.diagnostics() else {
                panic!("{src} {:?}", output.diagnostics())
            };
            assert_eq!(
                d.code.as_deref(),
                Some(format!("E_MIDDLE_{code}").as_str()),
                "{src} {d:?}"
            );
            assert_eq!(&src[d.span.start..d.span.end], highlight);
            let [first] = d.related.as_slice() else {
                panic!("{src} {d:?}")
            };
            assert!(first.span.start < d.span.start);
            assert!(
                src[first.span.start..first.span.end].starts_with(related),
                "{d:?}"
            );
        }
    }
    let valid = format!(
        "{ROW} map f(r: Row) -> Row = update(r, done: r.done_next, done_next: r.done, flags.valid: 1, flags.cause: 0)"
    );
    assert!(check(&valid).diagnostics().is_empty());
}

#[test]
fn update_rejects_invalid_operands_and_preserves_user_calls() {
    for expr in [
        "update()",
        "update(r)",
        "update(r, 0)",
        "update(r.done, done: 1)",
        "update<Row>(r, done: 1)",
    ] {
        let src = format!("{ROW} map f(r: Row) -> Row = {expr}");
        assert!(!check(&src).diagnostics().is_empty(), "{expr}");
    }
    let src = "map update(x: Bit, y: Bit) -> Bit = x and y
               cell T(i: in Bit) -> v: Bit { v := update(i, y: 1) }";
    assert!(check(src).diagnostics().is_empty());
}

#[test]
fn update_checks_domain_and_readability() {
    let src = "bundle R<D: Domain> { reset_bit: Reset<D>, id: Bit }
    cell A<X: Domain, Y: Domain>(r: in R<X>, rst: in Reset<Y>) -> result: R<X> {
        result := update(r, reset_bit: rst)
    }";
    let output = check(src);
    let [d] = output.diagnostics() else {
        panic!("{:?}", output.diagnostics())
    };
    assert_eq!(d.code.as_deref(), Some("E_MIDDLE_TYPE_MISMATCH"));
    assert_eq!(d.related.len(), 1);
    let unreadable = "bundle R { done: Bit }
        interface I { payload: Bit, view sender { out payload } }
        cell A(r: in R, inp: in I.sender) -> result: R {
            result := update(r, done: inp.payload)
        }";
    assert!(
        check(unreadable)
            .diagnostics()
            .iter()
            .any(|d| d.code.as_deref() == Some("E_MIDDLE_NOT_READABLE"))
    );
}
