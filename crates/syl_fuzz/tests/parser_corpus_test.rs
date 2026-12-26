#[test]
fn every_positive_seed_reaches_typed_ir() {
    let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/parser");
    for entry in std::fs::read_dir(corpus).unwrap() {
        let path = entry.unwrap().path();
        let source = std::fs::read_to_string(&path).unwrap();
        let ast = syl_syntax::SourceParser::new(&source).parse_file().unwrap();
        let checked = syl_sema::SemanticSession::new(&[ast]).check();
        assert!(
            checked.diagnostics().is_empty(),
            "{}: {:?}",
            path.display(),
            checked.diagnostics()
        );
        assert!(checked.tir().is_some());
    }
}
