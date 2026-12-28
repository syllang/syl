use syl_sema::{SemanticSession, SemanticSourceFile, StageOutput, TirAnalysis};
use syl_span::{SourceId, Span};
use syl_syntax::SourceParser;

const TYPES: &str = "
    struct Item { n:nat }
    struct Box<T> { item:T }
    fn read(this value:Item) -> nat { value.n }
    fn boxed() -> Box<Item> { Box<Item> { item:Item {n:1} } }
";

fn check(body: &str) -> StageOutput<TirAnalysis> {
    let source = format!("{TYPES}\n{body}");
    let file = SourceParser::new(&source).parse_file().expect(&source);
    SemanticSession::new(&[file])
        .resolve_hir()
        .expect(&source)
        .check_tir_partial()
}

#[test]
fn validates_projections_before_constant_selection_and_folding() {
    for (source, projection) in [
        ("const K:nat = Item {n:1}.bad", "Item {n:1}.bad"),
        ("const K = boxed().item.bad", "boxed().item.bad"),
        ("const K = G.item.bad const G = boxed()", "G.item.bad"),
        ("const K = { let b = boxed() b.item.bad }", "b.item.bad"),
        (
            "const K = G.bad const G = { let b = boxed() b.item }",
            "G.bad",
        ),
        (
            "const K = { const B = boxed() Item { n:B.item.bad } }",
            "B.item.bad",
        ),
        ("const K = { var b = boxed() b.bad.n }", "b.bad"),
        ("const K = (boxed().bad).read()", "boxed().bad"),
        (
            "const K = match true {true=>1, false=>boxed().item.bad}",
            "boxed().item.bad",
        ),
        (
            "const K = select {true=>1,default=>boxed().item.bad}",
            "boxed().item.bad",
        ),
    ] {
        let result = check(source);
        let [error] = result.diagnostics() else {
            panic!("{source}\n{:?}", result.diagnostics());
        };
        assert_eq!(
            error.code.as_deref(),
            Some("E_MIDDLE_UNKNOWN_AGGREGATE_FIELD"),
            "{source}"
        );
        let full = format!("{TYPES}\n{source}");
        assert_eq!(&full[error.span.start..error.span.end], projection);
    }
}

#[test]
fn keeps_nested_fields_extension_calls_and_enum_variants_distinct() {
    for source in [
        "const K:nat = G.item.n const G = boxed()",
        "const K:nat = G.n const G = { let b = boxed() b.item }",
        "const K:nat = { let b = boxed() b.item.read() }",
        "const K:nat = (boxed().item.read)()",
        "const K:nat = (boxed().item).read()",
        "const K:nat = { const B = boxed() var c = B.item c.n }",
        "enum Op { Add } const K:Op = Op.Add",
    ] {
        let result = check(source);
        assert!(
            result.diagnostics().is_empty(),
            "{source}\n{:?}",
            result.diagnostics()
        );
    }
}

#[test]
fn a_missing_method_is_diagnosed_as_a_call() {
    let result = check("const K = boxed().item.bad()");
    let [error] = result.diagnostics() else {
        panic!("{:?}", result.diagnostics());
    };
    assert_eq!(error.code.as_deref(), Some("E_MIDDLE_UNKNOWN_METHOD"));
}

#[test]
fn a_nested_imported_projection_reports_the_use_site() {
    let library = format!("{TYPES}const CONFIG = boxed()");
    let library = SourceParser::new_in(&library, SourceId::new(1))
        .parse_file()
        .unwrap();
    let source = "use lib.CONFIG\nconst K = CONFIG.item.bad";
    let id = SourceId::new(2);
    let consumer = SourceParser::new_in(source, id).parse_file().unwrap();
    let result = SemanticSession::new_sources(vec![
        SemanticSourceFile::new(vec!["lib".into()], &library),
        SemanticSourceFile::new(vec!["app".into()], &consumer),
    ])
    .resolve_hir()
    .unwrap()
    .check_tir_partial();
    let [error] = result.diagnostics() else {
        panic!("{:?}", result.diagnostics());
    };
    assert_eq!(
        error.code.as_deref(),
        Some("E_MIDDLE_UNKNOWN_AGGREGATE_FIELD")
    );
    assert!(error.message.contains("Item"), "{error:?}");
    assert_eq!(
        error.span,
        Span::new_in(id, source.find("CONFIG.item").unwrap(), source.len())
    );
}

#[test]
fn a_cached_projection_diagnostic_follows_the_edited_source() {
    let source = "struct Item { n:nat }\r\nconst K = { let x = Item {n:1} x.bad }";
    let file = SourceParser::new_in(source, SourceId::new(3))
        .parse_file()
        .unwrap();
    let hir = SemanticSession::new(&[file]).resolve_hir_partial();
    let prefix = "// 🚦\r\n";
    let id = SourceId::new(6);
    let shift = |s: Span| Span::new_in(id, s.start + prefix.len(), s.end + prefix.len());
    let rechecked = hir.relocated(&shift).stage().check_tir_partial();
    let cached = hir.stage().check_tir_partial().relocated(&shift);
    assert_eq!(cached.diagnostics(), rechecked.diagnostics());
    let [error] = cached.diagnostics() else {
        panic!("{:?}", cached.diagnostics());
    };
    let start = source.find("x.bad").unwrap() + prefix.len();
    assert_eq!(error.span, Span::new_in(id, start, start + "x.bad".len()));
}
