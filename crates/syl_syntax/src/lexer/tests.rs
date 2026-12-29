use super::*;

#[test]
fn lexes_sample_expression() {
    let tokens = Lexer::new("const X = a + b * 3;").lex_all().unwrap();
    assert!(!tokens.is_empty());
    assert!(matches!(tokens[0].kind, TokenKind::KwConst));
}

#[test]
fn semantic_lexer_skips_trivia() {
    let tokens = Lexer::new("const X = 1; // keep me\nconst Y = 2;")
        .lex_all()
        .unwrap();

    assert!(
        tokens
            .iter()
            .all(|token| !matches!(token.kind, TokenKind::Ident(ref text) if text == "keep"))
    );
    assert_eq!(
        tokens
            .iter()
            .filter(|token| matches!(token.kind, TokenKind::KwConst))
            .count(),
        2
    );
}

#[test]
fn crlf_is_whitespace_after_all_three_comment_kinds() {
    let source = "//! module\r\n/// item\r\n// details\r\ncell X() {}";
    let lexemes = LosslessLexer::new(source).lex_all().unwrap();
    for (i, text) in ["//! module", "/// item", "// details"].iter().enumerate() {
        let comment = &lexemes[i * 2];
        let ending = &lexemes[i * 2 + 1];
        assert_eq!(comment.text.as_ref(), *text);
        assert_eq!(ending.kind, LexemeKind::Whitespace);
        assert_eq!(ending.text.as_ref(), "\r\n");
        assert_eq!(comment.span.end, ending.span.start);
    }
}

#[test]
fn lossless_lexer_preserves_whitespace_and_line_comments() {
    let source = "const X = 1; // keep me\nconst Y = 2;";
    let lexemes = LosslessLexer::new(source).lex_all().unwrap();
    let facts: Vec<_> = lexemes
        .iter()
        .map(|lexeme| {
            (
                &lexeme.kind,
                lexeme.span.start,
                lexeme.span.end,
                lexeme.text.as_ref(),
            )
        })
        .collect();

    assert!(matches!(facts[0].0, LexemeKind::Token(TokenKind::KwConst)));
    assert!(matches!(facts[1].0, LexemeKind::Whitespace));
    assert_eq!(facts[1].3, " ");
    let comment = lexemes
        .iter()
        .find(|lexeme| matches!(lexeme.kind, LexemeKind::LineComment))
        .expect("line comment should be retained as trivia");
    assert_eq!(comment.text.as_ref(), "// keep me");
    assert_eq!(comment.span.start, source.find("//").unwrap());
    assert_eq!(comment.span.end, comment.span.start + "// keep me".len());
    assert!(matches!(
        lexemes
            .iter()
            .find(|lexeme| lexeme.text.as_ref() == "\n")
            .map(|lexeme| &lexeme.kind),
        Some(LexemeKind::Whitespace)
    ));
}
