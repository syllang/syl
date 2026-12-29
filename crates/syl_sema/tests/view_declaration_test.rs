use syl_sema::SemanticSession;
use syl_span::{Diagnostic, SourceId, Span};
use syl_syntax::SourceParser;

fn diagnostics(source: &str) -> Vec<Diagnostic> {
    let file = SourceParser::new_in(source, SourceId::new(7))
        .parse_file()
        .expect(source);
    SemanticSession::new(&[file]).check().diagnostics().to_vec()
}

fn one_error(source: &str, code: &str) -> Diagnostic {
    let errors = diagnostics(source);
    assert_eq!(errors.len(), 1, "{source}\n{errors:?}");
    assert_eq!(
        errors[0].code.as_deref(),
        Some(code),
        "{source}\n{errors:?}"
    );
    errors.into_iter().next().unwrap()
}

fn token(source: &str, name: &str, occurrence: usize) -> Span {
    let (start, _) = source.match_indices(name).nth(occurrence).unwrap();
    Span::new_in(SourceId::new(7), start, start + name.len())
}

#[test]
fn unknown_members_are_diagnosed_on_declaration_even_without_a_user() {
    for direction in ["in", "out", "inout"] {
        for caller in ["", "cell Top(p:in [2] Flow<Bit>.tap) {}"] {
            let source = format!(
                "interface Flow<T> {{ data:T view tap {{ {direction} // missing\n ghost }} }} {caller}"
            );
            let error = one_error(&source, "E_MIDDLE_UNKNOWN_AGGREGATE_FIELD");
            assert_eq!(error.span, token(&source, "ghost", 0));
            assert!(error.message.contains("ghost") && error.message.contains("Flow"));
        }
    }
}

#[test]
fn repeated_members_cannot_merge_directions_or_create_duplicate_pins() {
    for declarations in [
        "in valid in valid",
        "out valid in valid",
        "inout valid out valid",
    ] {
        let source = format!("interface Link {{ valid:Bit view tap {{ {declarations} }} }}");
        let error = one_error(&source, "E_MIDDLE_DUPLICATE_AGGREGATE_FIELD");
        assert_eq!(error.span, token(&source, "valid", 2));
        assert!(error.message.contains("Link.tap") && error.message.contains("valid"));
        assert_eq!(error.related[0].span, token(&source, "valid", 1));
    }
}

#[test]
fn repeated_view_names_refer_back_to_the_first_declaration() {
    let source = r#"
        interface Bus {
            a:Bit b:Bit
            view side { in a }
            view // 同名
              side { out b }
            view side { inout a }
        }
    "#;
    let errors = diagnostics(source);
    assert_eq!(errors.len(), 2, "{errors:?}");
    for (index, error) in errors.iter().enumerate() {
        assert_eq!(error.code.as_deref(), Some("E_MIDDLE_DUPLICATE_VIEW"));
        assert!(error.message.contains("Bus") && error.message.contains("side"));
        assert_eq!(error.span, token(source, "side", index + 1));
        assert_eq!(error.related[0].span, token(source, "side", 0));
    }
}

#[test]
fn independent_view_errors_report_each_bad_token_once_in_source_order() {
    let source = r#"
        interface Flow {
            data:Bit
            view tap { in z_missing in a_missing out z_missing }
            view tap { in data }
        }
    "#;
    let errors = diagnostics(source);
    let expected = [
        ("z_missing", 0, "E_MIDDLE_UNKNOWN_AGGREGATE_FIELD"),
        ("a_missing", 0, "E_MIDDLE_UNKNOWN_AGGREGATE_FIELD"),
        ("z_missing", 1, "E_MIDDLE_DUPLICATE_AGGREGATE_FIELD"),
        ("tap", 1, "E_MIDDLE_DUPLICATE_VIEW"),
    ];
    assert_eq!(errors.len(), expected.len(), "{errors:?}");
    for (error, (name, occurrence, code)) in errors.iter().zip(expected) {
        assert_eq!(error.code.as_deref(), Some(code));
        assert_eq!(error.span, token(source, name, occurrence));
    }
}

#[test]
fn partial_views_can_reuse_names_across_scopes_and_refer_to_later_fields() {
    let source = r#"
        interface Link<T> {
            view tap { in valid }
            view sink { in valid out ready }
            view empty {}
            data:T valid:Bit ready:Bit
        }
        interface Other { valid:Bit view tap { inout valid } }
        cell Top(s:in Link<UInt<7>>.tap, y:out Bit) { y:=s.valid }
    "#;
    let errors = diagnostics(source);
    assert!(errors.is_empty(), "{errors:?}");
    let hidden = source.replace("y:=s.valid", "y:=s.ready");
    let error = one_error(&hidden, "E_MIDDLE_MISSING_AGGREGATE_FIELD");
    assert!(error.message.contains("ready"));
}
