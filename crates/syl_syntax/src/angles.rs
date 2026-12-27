//! Paired generic delimiters shared by expression lookahead and layout.
//! A comparison must not claim a later `>` from another operand or group.
use crate::token::TokenKind as K;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Angle {
    Plain,
    Generic,
    Application,
}

#[derive(PartialEq)]
enum Context {
    Parameters,
    Type,
    Expression,
}

struct Opening {
    index: usize,
    depth: usize,
    context: Context,
}

/// Index roles by the caller's tokens. Formatting uses sparse indices that
/// skip trivia, and the parser uses the same classification on dense tokens.
pub(crate) fn classify<'a>(
    length: usize,
    syntax: impl Iterator<Item = (usize, &'a K)>,
) -> Box<[Angle]> {
    let mut roles = vec![Angle::Plain; length];
    let mut angles: Vec<Opening> = Vec::new();
    let mut depth = 0usize;
    let mut prev: Option<&K> = None;
    let mut prev_gt_operator = false;
    let mut before_path: Option<&K> = None;
    let mut syntax = syntax.peekable();
    while let Some((index, kind)) = syntax.next() {
        match kind {
            K::Lt => {
                let context = match before_path {
                    _ if !matches!(prev, Some(K::Ident(_))) => Context::Expression,
                    Some(K::KwBundle | K::KwInterface | K::KwCell | K::KwMap | K::KwStruct) => {
                        Context::Parameters
                    }
                    Some(K::KwIn | K::KwOut | K::KwInOut | K::Colon | K::Arrow | K::RBracket) => {
                        Context::Type
                    }
                    Some(K::Lt | K::Comma)
                        if angles.last().is_some_and(|open| open.depth == depth) =>
                    {
                        Context::Type
                    }
                    _ => Context::Expression,
                };
                angles.push(Opening {
                    index,
                    depth,
                    context,
                });
            }
            K::Gt | K::GtEq => {
                // Parameter lists end at a port list or body. Preserve
                // shifts such as `W: nat = N >> (1)` inside a default.
                let application =
                    *kind == K::Gt && matches!(syntax.peek(), Some((_, K::LParen | K::LBrace)));
                if let Some(open) = angles.pop_if(|open| {
                    open.depth == depth
                        && match open.context {
                            Context::Parameters => application && !prev_gt_operator,
                            // The type parser can split `UInt<8>=value`.
                            Context::Type => true,
                            Context::Expression => *kind == K::Gt,
                        }
                }) && (application || open.context != Context::Expression)
                {
                    roles[open.index] = if application && open.context != Context::Parameters {
                        Angle::Application
                    } else {
                        Angle::Generic
                    };
                    roles[index] = Angle::Generic;
                }
            }
            K::LParen | K::LBracket | K::LBrace => {
                if *kind == K::LBrace {
                    while angles.last().is_some_and(|open| open.depth == depth) {
                        angles.pop();
                    }
                }
                depth += 1;
            }
            K::RParen | K::RBracket | K::RBrace => {
                while angles.last().is_some_and(|open| open.depth == depth) {
                    angles.pop();
                }
                depth = depth.saturating_sub(1);
            }
            K::Ident(_) | K::Int(_) | K::Bool(_) | K::Dot | K::Comma => {}
            _ => {
                // Operators belong to defaults and array lengths, never
                // directly to a type argument. A nested group isolates them.
                while angles
                    .last()
                    .is_some_and(|open| open.depth == depth && open.context != Context::Parameters)
                {
                    angles.pop();
                }
            }
        }
        // Use the token before the complete path in `pkg.Packet<T>`.
        if matches!(kind, K::Ident(_)) && !matches!(prev, Some(K::Dot)) {
            before_path = prev;
        }
        prev_gt_operator = *kind == K::Gt && roles[index] == Angle::Plain;
        prev = Some(kind);
    }
    roles.into_boxed_slice()
}
