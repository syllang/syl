use syl_sema::SemanticSession;
use syl_span::Diagnostic;
use syl_syntax::SourceParser;

fn diagnostics(source: &str) -> Vec<Diagnostic> {
    let file = SourceParser::new(source).parse_file().expect(source);
    SemanticSession::new(&[file]).check().diagnostics().to_vec()
}

fn assert_duplicate(source: &str, ty: &str, field: &str) {
    let errors = diagnostics(source);
    let [error] = errors.as_slice() else {
        panic!("{source}\n{errors:?}");
    };
    assert_eq!(
        error.code.as_deref(),
        Some("E_MIDDLE_DUPLICATE_AGGREGATE_FIELD")
    );
    assert!(error.message.contains(ty), "{error:?}");
    assert_eq!(&source[error.span.start..error.span.end], field);
    let [first] = error.related.as_slice() else {
        panic!("{error:?}");
    };
    assert_eq!(&source[first.span.start..first.span.end], field);
    assert!(first.span.end < error.span.start, "{error:?}");
}

#[test]
fn field_declarations_are_unique_within_each_type() {
    for source in [
        "struct Pair { left:nat, right:nat, left : bool }",
        "bundle Pair<T> { left:T, right:T, left : T }",
        "interface Pair { left:Bit, right:Bit, left : Bit view read { in left, in right } }",
    ] {
        assert_duplicate(source, "Pair", "left");
    }
    let source = "struct Config { data:nat } bundle Payload { data:Bit }
                  interface Bus { data:Bit view sink { in data } view source { out data } }";
    assert!(diagnostics(source).is_empty());
}
