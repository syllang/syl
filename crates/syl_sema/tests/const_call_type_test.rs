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
