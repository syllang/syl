use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

fn diagnostics(source: &str) -> Vec<syl_span::Diagnostic> {
    let file = SourceParser::new(source).parse_file().expect(source);
    SemanticSession::new(&[file]).check().diagnostics().to_vec()
}

#[test]
fn unknown_fields_cannot_alias_a_different_signal_or_bypass_its_capabilities() {
    for body in [
        "cell Top(a:in Packet, a_bad:in Bit, y:out Bit) { y := a.bad }",
        "cell Top(a:in Packet, a_bad:out Bit, y:out Bit) { a_bad := 1 y := a.bad }",
        "cell Top(a:out Packet, a_bad:out Bit) { a.data := 1 a.bad := 0 }",
        "cell Top(a:out Packet, a_bad:out Bit) { a.data := 1 place Copy(y:a.bad) }",
        "cell Top(a:in Bit, a_bad:in Bit, y:out Bit) { y := a.bad }",
        "cell Top<T>(a:in T, a_bad:in Bit, y:out Bit) { y := a.bad }",
        "map get(a:Packet) -> Bit = a.bad
         cell Top(a:in Packet, a_bad:in Bit, y:out Bit) { y := get(a) }",
    ] {
        let source =
            format!("bundle Packet {{ data:Bit }} cell Copy(y:out Bit) {{ y := 1 }} {body}");
        let errors = diagnostics(&source);
        let error = errors
            .iter()
            .find(|e| e.code.as_deref() == Some("E_MIDDLE_UNKNOWN_AGGREGATE_FIELD"))
            .unwrap_or_else(|| panic!("{source}\n{errors:?}"));
        assert_eq!(&source[error.span.start..error.span.end], "a.bad");
        assert!(
            error.message.contains("field bad does not exist"),
            "{error:?}"
        );
    }
}

#[test]
fn nested_missing_field_reports_its_concrete_type_and_source_expression() {
    let source = r#"
        bundle Item<T> { payload:T }
        bundle Frame<T> { item:Item<T> }
        cell Top(a:in [2] Frame<UInt<7>>, y:out Bit) {
            y := a[1].item.missing
        }
    "#;
    let errors = diagnostics(source);
    let [error] = errors.as_slice() else {
        panic!("{errors:?}");
    };
    assert_eq!(
        error.code.as_deref(),
        Some("E_MIDDLE_UNKNOWN_AGGREGATE_FIELD")
    );
    assert_eq!(
        &source[error.span.start..error.span.end],
        "a[1].item.missing"
    );
    assert!(
        error
            .message
            .contains("field missing does not exist on Item<UInt<7>>"),
        "{error:?}"
    );
}

#[test]
fn selecting_a_field_from_a_packed_bundle_array_requires_an_index() {
    let prelude = "bundle Packet { flag:Bit, data:UInt<3> }";
    for body in [
        "cell Top(a:in [2] Packet, y:out [2] UInt<3>) { y := a.data }",
        "cell Top(a:out [2] Packet, x:in [2] UInt<3>) { a.data := x }",
        "cell Top<N:nat>(a:in [N] Packet, y:out [N] UInt<3>) { y := a.data }",
        "map get(a:[2] Packet) -> [2] UInt<3> = a.data",
        "cell Drive(y:out [2] UInt<3>) { y := zero() }
         cell Top(a:out [2] Packet) { place Drive(y:a.data) }",
    ] {
        let source = format!("{prelude} {body}");
        let errors = diagnostics(&source);
        let error = errors
            .iter()
            .find(|e| {
                e.code.as_deref() == Some("E_MIDDLE_TYPE_MISMATCH")
                    && e.message.contains("a[i].data")
            })
            .unwrap_or_else(|| panic!("{source}\n{errors:?}"));
        assert_eq!(&source[error.span.start..error.span.end], "a.data");
    }
    let valid = format!(
        "{prelude} {}",
        r#"
        interface Link<T> { data:T view tap { in data } }
        cell Top(a:in [2] Packet, b:in [2] Link<UInt<3>>.tap,
                 index:in Bit, y:out UInt<3>, z:out [2] UInt<3>) {
            y := a[index].data
            z := b.data
        }
    "#
    );
    let errors = diagnostics(&valid);
    assert!(errors.is_empty(), "{errors:?}");
}
