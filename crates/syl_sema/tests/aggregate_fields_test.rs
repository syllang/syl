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

#[test]
fn each_literal_requires_exactly_its_declared_fields() {
    for (prefix, ty, body) in [
        (
            "bundle Pair { left:Bit, right:Bit }",
            "Pair",
            "cell Build(p:out Pair) { p := $ }",
        ),
        (
            "bundle Pair<T> { left:T, right:T }",
            "Pair<Bit>",
            "map pair() -> Pair<Bit> = $",
        ),
        (
            "bundle Pair<T> { left:T, right:T }",
            "Pair<Bit>",
            "cell Top(p:out Pair<Bit>) { let x:Pair<Bit> = $ let y=x p:=y }",
        ),
        (
            "bundle Pair { left:Bit, right:Bit }",
            "Pair",
            "cell Top(clk:in Clock, rst:in Reset) { reg r:Pair reset(rst,$) next r:=r }",
        ),
        (
            "struct Pair<T> { left:T, right:T }",
            "Pair<nat>",
            "fn pair() -> Pair<nat> { $ }",
        ),
        (
            "struct Pair { left:nat, right:nat }",
            "Pair",
            "const C:Pair = $",
        ),
        (
            "struct Pair { left:nat, right:nat }",
            "Pair",
            "fn get(p:Pair)->nat {p.left} const C:nat=get($)",
        ),
        (
            "struct Pair { left:nat, right:nat }",
            "Pair",
            "cell Top() { const C:Pair = $ }",
        ),
    ] {
        let source = |fields: &str| {
            let literal = format!("{ty} {{ {fields} }}");
            format!("{prefix}\n{}", body.replace('$', &literal))
        };
        let valid = source("right:0, left:1");
        let errors = diagnostics(&valid);
        assert!(errors.is_empty(), "{valid}\n{errors:?}");
        assert_duplicate(&source("left:1, right:0, left  : 0"), ty, "left");

        for (fields, code, highlight) in [
            (
                "left:1",
                "E_MIDDLE_MISSING_AGGREGATE_FIELD",
                format!("{ty} {{ left:1 }}"),
            ),
            (
                "left:1, typo : 1, right:0",
                "E_MIDDLE_UNKNOWN_AGGREGATE_FIELD",
                "typo".into(),
            ),
        ] {
            let source = source(fields);
            let errors = diagnostics(&source);
            let [error] = errors.as_slice() else {
                panic!("{source}\n{errors:?}");
            };
            assert_eq!(error.code.as_deref(), Some(code), "{source}");
            assert!(error.message.contains(ty), "{error:?}");
            assert_eq!(&source[error.span.start..error.span.end], highlight);
        }
    }
}

#[test]
fn nested_literals_track_their_own_first_occurrence_and_report_missing_fields() {
    let source = "bundle Pair<T> { left:T, right:T }
        cell Top(p:out Pair<Pair<Bit>>) {
            p := Pair<Pair<Bit>> {
                left: Pair<Bit> { left:0, left:1, left:0 },
                right: Pair<Bit> { left:1, right:0 }
            }
        }";
    let first = source.find("left:0").unwrap();
    let errors = diagnostics(source);
    let mut duplicates = Vec::new();
    let mut missing = Vec::new();
    for error in errors {
        match error.code.as_deref() {
            Some("E_MIDDLE_DUPLICATE_AGGREGATE_FIELD") => {
                assert_eq!(error.related[0].span.start, first);
                duplicates.push(error.span.start);
            }
            Some("E_MIDDLE_MISSING_AGGREGATE_FIELD") => {
                assert!(error.message.contains("right"), "{error:?}");
                missing.push(&source[error.span.start..error.span.end]);
            }
            _ => panic!("{error:?}"),
        }
    }
    duplicates.sort_unstable();
    assert_eq!(
        duplicates,
        [
            source.find("left:1").unwrap(),
            source.rfind("left:0").unwrap()
        ]
    );
    assert_eq!(missing, ["Pair<Bit> { left:0, left:1, left:0 }"]);
}

#[test]
fn rechecking_relocated_hir_moves_both_duplicate_field_locations() {
    use syl_span::{SourceId, Span};

    let source = "bundle Pair { left:Bit, right:Bit }\n\
        cell Top(a:in Bit, p:out Pair) { p := Pair { left:a, left:not a, right:0 } }";
    let file = SourceParser::new_in(source, SourceId::new(1))
        .parse_file()
        .unwrap();
    let hir = SemanticSession::new(&[file]).resolve_hir_partial();
    let prefix = "// moved 💡\r\n";
    let current = format!("{prefix}{source}");
    let id = SourceId::new(7);
    let shift = |span: Span| Span::new_in(id, span.start + prefix.len(), span.end + prefix.len());

    let rechecked = hir.relocated(&shift).stage().check_tir_partial();
    let cached = hir.stage().check_tir_partial().relocated(&shift);
    assert_eq!(rechecked.diagnostics(), cached.diagnostics());
    let [error] = rechecked.diagnostics() else {
        panic!("{:?}", rechecked.diagnostics());
    };
    let name_at = |text: &str| {
        let start = current.find(text).unwrap();
        Span::new_in(id, start, start + "left".len())
    };
    assert_eq!(error.span, name_at("left:not a"));
    assert_eq!(error.related[0].span, name_at("left:a"));
}

#[test]
fn wide_literals_report_only_the_first_missing_field_in_declaration_order() {
    use std::fmt::Write;

    for (kind, ty) in [("bundle", "Bit"), ("struct", "nat")] {
        let mut source = format!("{kind} Packet {{ head:{ty}, zed:{ty}, alpha:{ty},");
        for index in 3..128 {
            write!(source, " x{index}:{ty},").unwrap();
        }
        source.push_str(" }\n");
        let mut expected = Vec::new();
        for index in 0..128 {
            if kind == "bundle" {
                write!(source, "map f{index}()->Packet = ").unwrap();
            } else {
                write!(source, "const C{index}:Packet = ").unwrap();
            }
            let (literal, missing) = if index % 2 == 0 {
                ("Packet { head:1 }", "zed")
            } else {
                ("Packet { zed:1 }", "head")
            };
            expected.push((source.len(), literal, missing));
            writeln!(source, "{literal}").unwrap();
        }
        let errors = diagnostics(&source);
        assert_eq!(errors.len(), expected.len(), "{kind}");
        for (error, (start, literal, missing)) in errors.iter().zip(expected) {
            assert_eq!(
                error.code.as_deref(),
                Some("E_MIDDLE_MISSING_AGGREGATE_FIELD")
            );
            assert_eq!(
                error.message,
                format!("aggregate field {missing} is missing for Packet")
            );
            assert_eq!(error.span.start, start);
            assert_eq!(&source[start..error.span.end], literal);
        }
    }
}

#[test]
fn limiting_omissions_keeps_duplicate_and_unknown_field_diagnostics() {
    let errors = diagnostics(
        "bundle Packet { head:Bit, zed:Bit, alpha:Bit }
        map make()->Packet = Packet { head:0, head:1, typo:1 }",
    );
    let codes: Vec<_> = errors
        .iter()
        .map(|error| error.code.as_deref().unwrap())
        .collect();
    assert_eq!(
        codes,
        [
            "E_MIDDLE_DUPLICATE_AGGREGATE_FIELD",
            "E_MIDDLE_UNKNOWN_AGGREGATE_FIELD",
            "E_MIDDLE_MISSING_AGGREGATE_FIELD",
        ]
    );
    assert!(errors[2].message.contains("zed"));
}

#[test]
fn reordered_fields_keep_their_instantiated_type_after_an_omission() {
    for (source, bad_value) in [
        (
            "bundle Frame<T> { tag:Bit, valid:Bit, payload:T }
             map build(x:Bit)->Frame<UInt<5>> = Frame<UInt<5>> { payload:x, valid:0 }",
            "x",
        ),
        (
            "struct Frame<T> { tag:nat, valid:bool, payload:T }
             const V:Frame<nat> = Frame<nat> { payload:false, valid:true }",
            "false",
        ),
        (
            "struct Frame<T> { tag:nat, valid:bool, payload:T }
             fn build()->Frame<nat> { Frame<nat> { payload:false, valid:true } }",
            "false",
        ),
    ] {
        let errors = diagnostics(source);
        let [missing, mismatch] = errors.as_slice() else {
            panic!("{source}\n{errors:?}");
        };
        assert_eq!(
            missing.code.as_deref(),
            Some("E_MIDDLE_MISSING_AGGREGATE_FIELD")
        );
        assert!(missing.message.contains("tag"));
        assert_eq!(mismatch.code.as_deref(), Some("E_MIDDLE_TYPE_MISMATCH"));
        assert_eq!(&source[mismatch.span.start..mismatch.span.end], bad_value);
    }
}
