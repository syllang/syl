//! Whitespace-only layout. Keep user line breaks (including those which
//! attach documentation), strings, and every non-whitespace lexeme verbatim.
use crate::angles::{self, Angle};
use crate::lexer::{Lexeme, LexemeKind, LosslessLexer, TokenKind as K};

/// Format a source document with four-space indentation. Leave unlexable
/// documents, mismatched closers, and token-changing layouts untouched.
pub fn format_source(source: &str) -> String {
    let Ok(tokens) = LosslessLexer::new(source).lex_all() else {
        return source.to_owned();
    };
    let Some(output) = layout(&tokens) else {
        return source.to_owned();
    };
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

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Block,
    Compact,
    Parens,
    Generic,
    ArrayType,
    Index,
}

impl Group {
    fn closed_by(self, text: &str) -> bool {
        match self {
            Self::Block | Self::Compact => text == "}",
            Self::Parens => text == ")",
            Self::ArrayType | Self::Index => text == "]",
            Self::Generic => matches!(text, ">" | ">="),
        }
    }
}

#[derive(Default)]
struct Previous<'a> {
    text: &'a str,
    ends_value: bool,
    tight_right: bool,
    continues: bool,
}

impl Previous<'_> {
    fn joins(&self, text: &str) -> bool {
        self.tight_right
            || matches!(text, ")" | "]" | "," | ";" | ".." | ":")
            || (self.text == "{" && text == "}")
            || (self.ends_value && matches!(text, "(" | "[" | "."))
    }

    fn split(&self, text: &str, enclosing: Option<Group>, closed: Option<Group>) -> bool {
        (self.text == "{" && text != "}" && enclosing != Some(Group::Compact))
            || (text == "}" && self.text != "{" && closed != Some(Group::Compact))
            || self.text == ";"
            || (self.text == "}"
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
                ))
    }

    fn open(&self, text: &str, generic: bool, nested: bool, rest: &[Lexeme]) -> Option<Group> {
        match text {
            "{" if (nested || matches!(self.text, "select" | "unique" | "priority"))
                && compact_body(rest) =>
            {
                Some(Group::Compact)
            }
            "{" => Some(Group::Block),
            "(" => Some(Group::Parens),
            "<" if generic => Some(Group::Generic),
            "[" if self.ends_value => Some(Group::Index),
            "[" => Some(Group::ArrayType),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Frame {
    group: Group,
    // Align a closer with the line where its group opened. Several opening
    // parentheses on one line still need just one level on the next line.
    indent: usize,
    statement: usize,
}

fn compact_body(rest: &[Lexeme]) -> bool {
    // Keep one-line guard clauses, select expressions and simple generated
    // wiring compact. Stop at the next opening brace to avoid rescanning.
    for token in rest {
        match token.text.as_ref() {
            "}" => return true,
            "{" | ";" => return false,
            text if text.contains('\n') => return false,
            _ => {}
        }
    }
    false
}

fn operator(text: &str) -> bool {
    matches!(
        text,
        "+" | "-"
            | "*"
            | "/"
            | "%"
            | "<<"
            | ">"
            | "<"
            | "<="
            | ">="
            | "=="
            | "!="
            | "&&"
            | "||"
            | "and"
            | "or"
            | "eq"
            | "xor"
            | "."
            | ".."
            | "="
            | ":="
            | "=>"
            | "->"
    )
}

fn layout(tokens: &[Lexeme]) -> Option<String> {
    let mut out = String::with_capacity(tokens.last().map_or(0, |t| t.span.end));
    // Pick the first layout newline, skipping line breaks inside strings.
    let crlf = tokens
        .iter()
        .filter(|token| token.kind == LexemeKind::Whitespace)
        .find_map(|token| token.text.split_once('\n'))
        .is_some_and(|(prefix, _)| prefix.ends_with('\r'));
    let newline = if crlf { "\r\n" } else { "\n" };
    let mut groups = Vec::<Frame>::new();
    let mut indent = 0;
    let mut header_indent = None;
    let mut statement = 0;
    let mut breaks = 0;
    let mut prev = Previous::default();
    let syntax = tokens
        .iter()
        .enumerate()
        .filter_map(|(i, token)| match &token.kind {
            LexemeKind::Token(kind) => Some((i, kind)),
            _ => None,
        });
    let delimiters = angles::classify(tokens.len(), syntax);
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
        let generic = delimiters[i] != Angle::Plain;
        let closing = matches!(text, "}" | ")" | "]") || (generic && text != "<");
        // An editor buffer may still have open groups. A mismatched closer
        // would corrupt later indentation and can change a compact body
        // into a multiline body on the second formatting pass.
        let closed = if closing {
            let frame = groups.pop().filter(|f| f.group.closed_by(text))?;
            statement = frame.statement;
            Some(frame)
        } else {
            None
        };
        let enclosing = groups.last().map(|f| f.group);
        let closed_group = closed.map(|f| f.group);
        let infix = !generic && operator(text);
        // Right shifts are lexed as adjacent greater-than tokens. Separating
        // those tokens would change the expression even after re-lexing.
        let shift = text == ">" && i > 0 && tokens[i - 1].text.as_ref() == ">";
        let split = !comment && prev.split(text, enclosing, closed_group);
        if !out.is_empty() {
            if breaks > 0 || split {
                out.push_str(newline);
                if breaks > 1 {
                    out.push_str(newline);
                }
                let base = groups.last().map_or(0, |frame| frame.indent + 1);
                indent = if let Some(closed) = closed {
                    closed.indent
                } else if prev.continues || (prev.ends_value && infix) {
                    // Long operator chains share one hanging indent. A call
                    // already broken over lines supplies at least that much.
                    base.max(statement + 1)
                } else {
                    statement = base;
                    base
                };
                out.extend(std::iter::repeat_n(' ', indent * 4));
            } else if comment || !(shift || generic || prev.joins(text)) {
                out.push(' ');
            }
        }
        out.push_str(text);
        breaks = 0;
        if comment {
            continue;
        }
        // A continued condition must not shift the entire generated
        // block. Anchor it at its controlling keyword, including when
        // `for` or `select` itself starts on a continuation line.
        match text {
            "if" | "while" | "for" | "match" | "select" | "cell" | "fn" => {
                header_indent = Some(indent);
            }
            "map" | "const" | ";" | "}" => header_indent = None,
            _ => {}
        }
        if let Some(group) = prev.open(text, generic, enclosing.is_some(), &tokens[i + 1..]) {
            groups.push(Frame {
                group,
                indent: if text == "{" {
                    header_indent.take().unwrap_or(indent)
                } else {
                    indent
                },
                statement,
            });
        }
        // A type prefix `[N] [M] T` and a projection `lanes[i][7:0]` have
        // different spacing. A named argument inside an index retains its
        // own colon spacing. Indexed part selects read `data[base +: width]`.
        let slice = text == ":" && enclosing == Some(Group::Index) && prev.text != "+";
        let unary_minus = text == "-" && !prev.ends_value;
        // Like Parser::expect_path_segment, treat these declaration keywords
        // as names at the start of an import path or after a path separator.
        let path_name = matches!(prev.text, "use" | ".")
            && matches!(token.kind, LexemeKind::Token(K::KwBundle | K::KwStruct));
        prev = Previous {
            text,
            ends_value: path_name
                || matches!(
                    token.kind,
                    LexemeKind::Token(K::Ident(_) | K::Int(_) | K::Bool(_) | K::Str(_) | K::KwThis)
                )
                || matches!(text, ")" | "}")
                || closed_group == Some(Group::Index)
                || (text == ">" && generic),
            tight_right: matches!(text, "(" | "[" | "." | ".." | "@" | "!")
                || (generic && text == "<")
                || unary_minus
                || slice,
            continues: infix || matches!(text, "not" | "!" | "return" | ":" | "in"),
        };
    }
    if !out.is_empty() {
        out.push_str(newline);
    }
    Some(out)
}

#[cfg(test)]
mod tests;
