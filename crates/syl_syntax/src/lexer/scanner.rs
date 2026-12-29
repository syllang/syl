use crate::token::{Token, TokenKind};
use syl_span::{Diagnostic, SourceId, Span};

#[non_exhaustive]
pub(super) struct Scanner<'a> {
    source: &'a str,
    chars: std::iter::Peekable<std::str::CharIndices<'a>>,
    source_id: SourceId,
}

impl<'a> Scanner<'a> {
    pub(super) fn new(source: &'a str) -> Self {
        Self::new_in(source, SourceId::default())
    }

    pub(super) fn new_in(source: &'a str, source_id: SourceId) -> Self {
        Self {
            source,
            chars: source.char_indices().peekable(),
            source_id,
        }
    }

    pub(super) fn peek(&mut self) -> Option<(usize, char)> {
        self.chars.peek().copied()
    }

    pub(super) fn next(&mut self) -> Option<(usize, char)> {
        self.chars.next()
    }

    pub(super) fn source_len(&self) -> usize {
        self.source.len()
    }

    pub(super) fn span(&self, start: usize, end: usize) -> Span {
        Span::new_in(self.source_id, start, end)
    }

    pub(super) fn text(&self, span: Span) -> Box<str> {
        self.source
            .get(span.start..span.end)
            .unwrap_or_default()
            .into()
    }

    pub(super) fn single(&mut self, kind: TokenKind) -> Token {
        let Some((i, ch)) = self.next() else {
            return Token::new(kind, Span::default());
        };
        Token::new(kind, self.span(i, i + ch.len_utf8()))
    }

    pub(super) fn lex_number(&mut self, diagnostics: &mut Vec<Diagnostic>) -> Token {
        let start = self.peek().map_or(self.source.len(), |(i, _)| i);
        let mut end = start;
        while let Some((i, ch)) = self.peek() {
            if !ch.is_ascii_alphanumeric() && ch != '_' {
                break;
            }
            end = i + 1;
            self.next();
        }
        let span = self.span(start, end);
        let text = &self.source[start..end];
        let (radix, digits) = match text.get(..2) {
            Some("0x" | "0X") => (16, &text[2..]),
            Some("0o" | "0O") => (8, &text[2..]),
            Some("0b" | "0B") => (2, &text[2..]),
            _ => (10, text),
        };
        let result = if digits.is_empty() {
            Err("expected digits after radix prefix")
        } else if digits.split('_').any(str::is_empty) {
            Err("integer separators must occur singly between digits")
        } else if !digits.chars().all(|c| c == '_' || c.is_digit(radix)) {
            Err("invalid digit in integer literal")
        } else {
            u128::from_str_radix(&digits.replace('_', ""), radix)
                .map_err(|_| "integer literal exceeds 128 bits")
        };
        let value = result.unwrap_or_else(|message| {
            diagnostics.push(
                Diagnostic::new(span, message)
                    .with_code("E_SYNTAX_INTEGER_LITERAL")
                    .with_source("syl_syntax::lexer"),
            );
            0
        });
        Token::new(TokenKind::Int(value), span)
    }

    pub(super) fn lex_ident_or_keyword(&mut self) -> Token {
        let Some((start, _)) = self.peek() else {
            return Token::new(TokenKind::Ident(String::new()), Span::default());
        };
        let mut end = start;
        let mut ident = String::new();
        while let Some((i, ch)) = self.peek() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ident.push(ch);
                end = i + ch.len_utf8();
                self.next();
            } else {
                break;
            }
        }
        let kind = match ident.as_str() {
            "const" => TokenKind::KwConst,
            "use" => TokenKind::KwUse,
            "fn" => TokenKind::KwFn,
            "let" => TokenKind::KwLet,
            "return" => TokenKind::KwReturn,
            "this" => TokenKind::KwThis,
            "var" => TokenKind::KwVar,
            "for" => TokenKind::KwFor,
            "while" => TokenKind::KwWhile,
            "if" => TokenKind::KwIf,
            "else" => TokenKind::KwElse,
            "enum" => TokenKind::KwEnum,
            "struct" => TokenKind::KwStruct,
            "bundle" => TokenKind::KwBundle,
            "interface" => TokenKind::KwInterface,
            "view" => TokenKind::KwView,
            "match" => TokenKind::KwMatch,
            "select" => TokenKind::KwSelect,
            "compile_error" => TokenKind::Ident(ident),
            "priority" => TokenKind::KwPriority,
            "unique" => TokenKind::KwUnique,
            "map" => TokenKind::KwMap,
            "cell" => TokenKind::KwCell,
            "inplace" => TokenKind::KwInplace,
            "extern" => TokenKind::KwExtern,
            "signal" => TokenKind::KwSignal,
            "reg" => TokenKind::KwReg,
            "place" => TokenKind::KwPlace,
            "next" => TokenKind::KwNext,
            "in" => TokenKind::KwIn,
            "inout" => TokenKind::KwInOut,
            "out" => TokenKind::KwOut,
            "and" => TokenKind::KwAnd,
            "or" => TokenKind::KwOr,
            "not" => TokenKind::KwNot,
            "xor" => TokenKind::KwXor,
            "eq" => TokenKind::KwEqWord,
            "true" => TokenKind::Bool(true),
            "false" => TokenKind::Bool(false),
            _ => TokenKind::Ident(ident),
        };
        Token::new(kind, self.span(start, end))
    }

    pub(super) fn lex_string(&mut self) -> Result<Token, Vec<Diagnostic>> {
        let Some((start, _)) = self.next() else {
            return Err(vec![
                self.string_diagnostic(Span::default(), "unterminated string literal"),
            ]);
        };
        let mut value = String::new();
        while let Some((i, ch)) = self.next() {
            if ch == '"' {
                return Ok(Token::new(TokenKind::Str(value), self.span(start, i + 1)));
            }
            if ch == '\\' {
                match self.next() {
                    Some((_, 'n')) => value.push('\n'),
                    Some((_, 't')) => value.push('\t'),
                    Some((_, '"')) => value.push('"'),
                    Some((_, '\\')) => value.push('\\'),
                    Some((j, other)) => {
                        return Err(vec![self.string_escape_diagnostic(
                            self.span(j, j + other.len_utf8()),
                            "unsupported string escape",
                        )]);
                    }
                    None => {
                        return Err(vec![self.string_diagnostic(
                            self.span(start, start + 1),
                            "unterminated string literal",
                        )]);
                    }
                }
            } else {
                value.push(ch);
            }
        }
        Err(vec![self.string_diagnostic(
            self.span(start, start + 1),
            "unterminated string literal",
        )])
    }

    pub(super) fn skip_whitespace(&mut self) -> Span {
        let Some((start, _)) = self.peek() else {
            return Span::default();
        };
        let mut end = start;
        while let Some((i, ch)) = self.peek() {
            if ch.is_whitespace() {
                end = i + ch.len_utf8();
                self.next();
            } else {
                break;
            }
        }
        self.span(start, end)
    }

    pub(super) fn skip_line_comment(&mut self) -> Span {
        let Some((start, _)) = self.peek() else {
            return Span::default();
        };
        let mut end = start;
        while let Some((i, ch)) = self.peek() {
            // A CRLF belongs entirely to the whitespace following the comment.
            if ch == '\n' || (ch == '\r' && self.peek_next('\n')) {
                break;
            }
            end = i + ch.len_utf8();
            self.next();
        }
        self.span(start, end)
    }

    pub(super) fn peek_digit(&self) -> bool {
        self.chars
            .clone()
            .nth(1)
            .is_some_and(|(_, c)| c.is_ascii_digit())
    }
    pub(super) fn peek_next(&mut self, expected: char) -> bool {
        let mut iter = self.chars.clone();
        iter.next();
        matches!(iter.next(), Some((_, ch)) if ch == expected)
    }

    pub(super) fn match_char(&mut self, expected: char) -> bool {
        matches!(self.chars.peek(), Some(&(_, ch)) if ch == expected) && self.next().is_some()
    }

    pub(super) fn unexpected_character_diagnostic(
        &self,
        span: Span,
        message: impl Into<String>,
    ) -> Diagnostic {
        Diagnostic::new(span, message)
            .with_code("E_SYNTAX_UNEXPECTED_CHARACTER")
            .with_source("syl_syntax::lexer")
    }

    fn string_diagnostic(&self, span: Span, message: impl Into<String>) -> Diagnostic {
        Diagnostic::new(span, message)
            .with_code("E_SYNTAX_UNTERMINATED_STRING")
            .with_source("syl_syntax::lexer")
    }

    fn string_escape_diagnostic(&self, span: Span, message: impl Into<String>) -> Diagnostic {
        Diagnostic::new(span, message)
            .with_code("E_SYNTAX_UNSUPPORTED_STRING_ESCAPE")
            .with_source("syl_syntax::lexer")
    }
}
