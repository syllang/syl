//! Whitespace-only layout. Keep user line breaks (including those which
//! attach documentation), strings, and every non-whitespace lexeme verbatim.
use crate::lexer::{Lexeme, LexemeKind, LosslessLexer};

/// Format a source document with four-space indentation. Leave unlexable
/// documents and any layout that would change tokenization untouched.
pub fn format_source(source: &str) -> String {
    let Ok(tokens) = LosslessLexer::new(source).lex_all() else {
        return source.to_owned();
    };
    let output = layout(&tokens);
    let significant = |token: &&Lexeme| token.kind != LexemeKind::Whitespace;
    if let Ok(after) = LosslessLexer::new(&output).lex_all()
        && tokens
            .iter()
            .filter(significant)
            .map(|t| &t.text)
            .eq(after.iter().filter(significant).map(|t| &t.text))
    {
        output
    } else {
        source.to_owned()
    }
}

fn layout(tokens: &[Lexeme]) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    let mut breaks = 0;
    let mut prev = "";
    let mut prev_ident = false;
    let mut angles = 0usize;
    let mut tight_right = false;
    for token in tokens {
        let text = token.text.as_ref();
        if token.kind == LexemeKind::Whitespace {
            breaks += text.matches('\n').count();
            continue;
        }
        let comment = matches!(
            token.kind,
            LexemeKind::LineComment | LexemeKind::DocComment | LexemeKind::InnerDocComment
        );
        if matches!(text, "}" | ")" | "]") {
            depth = depth.saturating_sub(1);
        }
        // Type parameters and projections bind tightly. Whitespace around
        // comparison operators stays distinct from generic argument lists.
        let open_angle = text == "<" && (prev.starts_with(char::is_uppercase) || prev_ident);
        let close_angle = text == ">" && angles > 0;
        if open_angle {
            angles += 1;
        }
        if close_angle {
            angles -= 1;
        }
        let split = !comment
            && ((prev == "{" && text != "}")
                || (text == "}" && prev != "{")
                || prev == ";"
                || (prev == "}"
                    && matches!(
                        text,
                        "cell"
                            | "fn"
                            | "map"
                            | "struct"
                            | "bundle"
                            | "interface"
                            | "view"
                            | "enum"
                            | "extern"
                    )));
        if !out.is_empty() {
            if breaks > 0 || split {
                out.push('\n');
                if breaks > 1 {
                    out.push('\n');
                }
                out.push_str(&"    ".repeat(depth));
            } else if comment || !(tight_right || open_angle || close_angle || joins(prev, text)) {
                out.push(' ');
            }
        }
        out.push_str(text);
        if matches!(text, "{" | "(" | "[") {
            depth += 1;
        }
        tight_right = open_angle;
        prev_ident = matches!(
            token.kind,
            LexemeKind::Token(crate::token::TokenKind::Ident(_))
        );
        prev = text;
        breaks = 0;
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn joins(left: &str, right: &str) -> bool {
    matches!(left, "(" | "[" | "." | ".." | "@" | "!")
        || matches!(right, ")" | "]" | "," | ";" | "." | ".." | ":")
        || (left == "{" && right == "}")
        || (matches!(right, "(" | "[")
            && !matches!(
                left,
                "if" | "while"
                    | "for"
                    | "match"
                    | "not"
                    | "return"
                    | "in"
                    | "out"
                    | "="
                    | ":="
                    | "->"
                    | "=>"
                    | ":"
                    | ","
                    | "+"
                    | "-"
                    | "*"
                    | "/"
                    | "and"
                    | "or"
                    | "xor"
                    | "eq"
                    | "=="
                    | "!="
            ))
}

#[cfg(test)]
mod tests;
