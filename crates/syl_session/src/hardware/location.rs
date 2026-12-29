use serde::{Serialize, Serializer};
use syl_span::{SourceMap, SourcePosition, SourceRange, Span};

/// A half-open source range in both bytes and zero-based UTF-16 coordinates.
///
/// Serialized locations retain the document URI. Numeric source IDs are local
/// to a snapshot and must never be persisted as document identities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct SourceLocation {
    pub uri: String,
    #[serde(serialize_with = "serialize_range")]
    pub range: SourceRange,
    pub byte_start: usize,
    pub byte_end: usize,
}

impl SourceLocation {
    /// Resolve an origin in its snapshot. Unknown files, invalid bounds and
    /// offsets inside a code point produce no location.
    pub fn from_span(map: &SourceMap, span: Span) -> Option<Self> {
        let file = map.file(span.source)?;
        file.text().get(span.start..span.end)?;
        Some(Self {
            uri: file.uri().to_owned(),
            range: file.utf16_range(span)?,
            byte_start: span.start,
            byte_end: span.end,
        })
    }
}

fn serialize_range<S: Serializer>(range: &SourceRange, serializer: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Position {
        line: usize,
        character: usize,
    }
    #[derive(Serialize)]
    struct Range {
        start: Position,
        end: Position,
    }
    let position = |p: SourcePosition| Position {
        line: p.line,
        character: p.character,
    };
    Range {
        start: position(range.start),
        end: position(range.end),
    }
    .serialize(serializer)
}

#[cfg(test)]
mod tests;
