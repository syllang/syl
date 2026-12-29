use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

#[test]
fn an_invalid_argument_is_reported_once_before_evaluating_its_call() {
    for usage in [
        "const W:nat=X",
        "const W=X",
        "const W:UInt<8> = X",
        "cell T(){const W:nat=X}",
        "cell T(){const W:SInt<8> = X}",
        "cell T<W:nat=X>(){}",
        "cell T(){for i in 0..X {}}",
        "fn outer()->nat{return X}",
    ] {
        for (arg, offending) in [
            ("count(1/0)", "0"),
            ("count(n:1/0)", "0"),
            ("count(count(1/0))", "0"),
            ("count(-1)", "-1"),
            ("count(true)", "true"),
            ("count(1%0)", "0"),
        ] {
            let source = format!(
                "fn count(n:nat)->nat{{return 1}} {}",
                usage.replace('X', arg)
            );
            let file = SourceParser::new(&source).parse_file().unwrap();
            let diagnostics = SemanticSession::new(&[file]).diagnostics();
            let [error] = diagnostics.as_slice() else {
                panic!("{source}\n{diagnostics:?}");
            };
            let expected = if offending == "0" {
                "E_MIDDLE_INVALID_CONST_BINARY"
            } else {
                "E_MIDDLE_TYPE_MISMATCH"
            };
            assert_eq!(error.code.as_deref(), Some(expected), "{source}");
            assert_eq!(
                &source[error.span.start..error.span.end],
                offending,
                "{source}"
            );
        }
    }
}

#[test]
fn an_invalid_argument_does_not_hide_its_siblings_or_later_constants() {
    let source = "fn pair(x:nat,y:nat)->nat{return 1}
        fn outer()->nat{return pair(pair(1/0,2),-1)}
        const W = pair(1,2%0)";
    let file = SourceParser::new(source).parse_file().unwrap();
    let diagnostics = SemanticSession::new(&[file]).diagnostics();
    let mut spans: Vec<_> = diagnostics.iter().map(|d| d.span.start).collect();
    spans.sort_unstable();
    assert_eq!(
        spans,
        [
            source.find("1/0").unwrap() + 2,
            source.find("-1").unwrap(),
            source.find("2%0").unwrap() + 2,
        ]
    );
}
