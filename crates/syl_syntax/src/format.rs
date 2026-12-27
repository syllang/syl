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

// Pair generic brackets before layout. An unmatched comparison such as
// `count < limit` must not tighten spaces or swallow a later type's `>`.
fn generic_delimiters(tokens: &[Lexeme]) -> Vec<bool> {
    use crate::token::TokenKind as K;
    let mut paired = vec![false; tokens.len()];
    let mut stack = Vec::new();
    let mut after_ident = false;
    for (i, token) in tokens.iter().enumerate() {
        let LexemeKind::Token(kind) = &token.kind else {
            continue;
        };
        match kind {
            K::Lt if after_ident => stack.push(i),
            K::Gt => {
                if let Some(open) = stack.pop() {
                    paired[open] = true;
                    paired[i] = true;
                }
            }
            K::Ident(_)
            | K::Int(_)
            | K::Bool(_)
            | K::Dot
            | K::Comma
            | K::Colon
            | K::LParen
            | K::RParen
            | K::LBracket
            | K::RBracket
            | K::Eq => {}
            _ => stack.clear(),
        }
        after_ident = matches!(kind, K::Ident(_));
    }
    paired
}

fn layout(tokens: &[Lexeme]) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    let mut breaks = 0;
    let mut prev = "";
    let delimiters = generic_delimiters(tokens);
    let mut tight_right = false;
    for (i, token) in tokens.iter().enumerate() {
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
        let open_angle = text == "<" && delimiters[i];
        let close_angle = text == ">" && delimiters[i];
        // The parser recognizes right shifts only for adjacent > tokens.
        let shift = text == ">" && i > 0 && tokens[i - 1].text.as_ref() == ">";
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
            } else if comment
                || !(tight_right
                    || shift
                    || open_angle
                    || close_angle
                    || (joins(prev, text)
                        && !(prev == ">" && text == "(" && !delimiters[i.saturating_sub(1)])))
            {
                out.push(' ');
            }
        }
        out.push_str(text);
        if matches!(text, "{" | "(" | "[") {
            depth += 1;
        }
        tight_right = open_angle;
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
                    | "<<"
                    | "<="
                    | ">="
                    | "<"
            ))
}

#[cfg(test)]
mod tests;
