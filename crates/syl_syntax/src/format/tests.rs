use super::*;

#[test]
fn comments_and_strings_survive_layout() {
    let input = "//! café\n/// Flag\ncell   F(clk:in Clock, x:in UInt<8>){ // body\n log( \"value {x:#x}\" ) // tail\n }";
    let formatted = format_source(input);
    assert_eq!(
        formatted,
        "//! café\n/// Flag\ncell F(clk: in Clock, x: in UInt<8>) { // body\n    log(\"value {x:#x}\") // tail\n}\n"
    );
    assert_eq!(format_source(&formatted), formatted);
}

#[test]
fn examples_keep_their_token_stream_and_parse() {
    for entry in std::fs::read_dir("../../examples/std").unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "syl") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let formatted = format_source(&source);
        assert_eq!(formatted, format_source(&formatted), "{}", path.display());
        assert!(
            crate::SourceParser::new(&formatted).parse_file().is_ok(),
            "{}",
            path.display()
        );
        let stream = |s: &str| {
            LosslessLexer::new(s)
                .lex_all()
                .unwrap()
                .into_iter()
                .filter(|t| t.kind != LexemeKind::Whitespace)
                .map(|t| t.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(stream(&source), stream(&formatted));
    }
}

#[test]
fn generic_and_comparison_delimiters_are_distinct() {
    let input =
        "cell Test<N:nat>(a:in UInt<N>){assert(a<3 and a>0)\nlet b=place Other<UInt<8>>(a:a)}";
    let formatted = format_source(input);
    assert!(
        formatted.contains("Test<N: nat>(a: in UInt<N>)"),
        "{formatted}"
    );
    assert!(formatted.contains("assert(a < 3 and a > 0)"), "{formatted}");
    assert!(
        formatted.contains("place Other<UInt<8>>(a: a)"),
        "{formatted}"
    );
    assert_eq!(format_source(&formatted), formatted);
}

#[test]
fn adjacent_right_shifts_remain_operators_after_layout() {
    let input = r#"@sv_attr("keep")
cell Shift(x:in UInt<max(1,8)>,s:in UInt<3>)->y:UInt<8>{
@sv_attr("keep") signal a:UInt<8>:=x>>s
y:=a>>>(s)
}"#;
    let formatted = format_source(input);
    assert!(
        formatted.contains(r#"@sv_attr("keep") signal a: UInt<8> := x >> s"#),
        "{formatted}"
    );
    assert!(formatted.contains("y := a >>> (s)"), "{formatted}");
    assert!(formatted.contains("UInt<max(1, 8)>"), "{formatted}");
    assert_eq!(format_source(&formatted), formatted);
    assert!(crate::SourceParser::new(&formatted).parse_file().is_ok());
}
