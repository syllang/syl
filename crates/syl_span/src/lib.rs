use std::fmt;

/// Source-map file identity.
///
/// Equality, ordering, and hashing are based only on the numeric slot allocated
/// by one `SourceMap`. The value is not stable across independent compiler
/// sessions unless an embedding layer explicitly remaps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct SourceId(pub usize);

impl SourceId {
    pub const UNKNOWN: Self = Self(usize::MAX);

    pub fn new(value: usize) -> Self {
        Self(value)
    }

    pub fn get(self) -> usize {
        self.0
    }

    pub fn is_unknown(self) -> bool {
        self == Self::UNKNOWN
    }
}

impl Default for SourceId {
    fn default() -> Self {
        Self::UNKNOWN
    }
}

/// Byte span in a registered source file.
///
/// `start` and `end` are byte offsets into the file text, and the span is
/// treated as a half-open range: `[start, end)`. `start` is inclusive and
/// `end` is exclusive.
///
/// `source` identifies which file the offsets belong to. `Span::new` uses
/// `SourceId::default()`, while `Span::new_in` records an explicit source id.
///
/// Equality, ordering, and hashing compare `(source, start, end)` exactly. This
/// is a source-map coordinate, not a semantic node identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[non_exhaustive]
pub struct Span {
    pub source: SourceId,
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self::new_in(SourceId::default(), start, end)
    }

    pub fn new_in(source: SourceId, start: usize, end: usize) -> Self {
        Self { source, start, end }
    }

    pub fn join(self, other: Span) -> Self {
        Self {
            source: self.source,
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

// Only lines containing non-ASCII text need checkpoints. Advancing to the
// next scalar boundary adds at most three bytes to the stride.
const UTF16_STRIDE: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Utf16Checkpoint {
    byte: usize,
    column: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SourceFile {
    id: SourceId,
    uri: String,
    embedded_uri: Option<Box<str>>,
    text: String,
    line_starts: Box<[usize]>,
    checkpoints: Box<[Utf16Checkpoint]>,
}

impl SourceFile {
    pub fn new(id: SourceId, uri: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        let (line_starts, checkpoints) = Self::line_index(&text);
        Self {
            id,
            uri: uri.into(),
            embedded_uri: None,
            text,
            line_starts,
            checkpoints,
        }
    }

    pub fn id(&self) -> SourceId {
        self.id
    }

    /// The live document identity, including its physical location for editors.
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// Identity for durable artifacts. Embedded sources live in a temporary
    /// directory while the session runs and have a separate, stable URI.
    pub fn artifact_uri(&self) -> &str {
        self.embedded_uri.as_deref().unwrap_or(&self.uri)
    }

    /// Public embedded source that can travel with a durable artifact.
    /// Ordinary files and editor overlays return `None` regardless of their URI.
    pub fn embedded_text(&self) -> Option<&str> {
        self.embedded_uri.as_ref().map(|_| self.text())
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn utf16_range(&self, span: Span) -> Option<SourceRange> {
        if span.source != self.id {
            return None;
        }
        Some(SourceRange::new(
            self.utf16_position(span.start),
            self.utf16_position(span.end),
        ))
    }

    /// Convert an LSP (line, UTF-16 character) position back to a byte offset.
    ///
    /// A position inside a surrogate pair resolves to the byte just after
    /// that scalar. Columns past the line clamp to the LF or end of file.
    /// A line past the last line also resolves to the end of the file.
    ///
    /// ```ignore
    /// # let file = SourceFile::new(SourceId::new(0), "test.syl", "a\nbc");
    /// // position (line 0, character 1) → byte offset 1 ('a' + 1)
    /// // position (line 1, character 0) → byte offset 2 (start of line 1)
    /// // position (line 9, character 0) → byte offset 4 (out of bounds → text.len())
    /// ```
    pub fn byte_offset_for_utf16_position(&self, position: SourcePosition) -> usize {
        let line_start = match self.line_starts.get(position.line) {
            Some(start) => *start,
            None => return self.text.len(),
        };
        let line_end = self.line_end(position.line);
        let Some(point) = self.checkpoint(line_start, line_end, position.character) else {
            return line_start + position.character.min(line_end - line_start);
        };
        let mut character = point.column;
        for (relative, ch) in self.text[point.byte..line_end].char_indices() {
            if character >= position.character {
                return point.byte + relative;
            }
            character += ch.len_utf16();
        }
        line_end
    }

    /// Converts a byte offset to an LSP-compatible (line, UTF-16 character) position.
    ///
    /// `line` is 0-based and found via binary search on `line_starts`.
    /// `character` is the number of UTF-16 code units from the start of the line
    /// to the byte offset. Multi-byte characters contribute their UTF-16 length
    /// (1 for BMP, 2 for supplementary chars via surrogate pairs).
    ///
    /// **Invariant:** If the offset falls in the middle of a multi-byte UTF-8
    /// character, it is clamped *backward* to the character boundary first.
    /// This means the returned position always points to a valid character
    /// start, never to a continuation byte.
    ///
    /// **Empty file:** return the origin directly instead of depending on the
    /// line lookup fallback chain.
    ///
    /// ```ignore
    /// # let file = SourceFile::new(SourceId::new(0), "test.syl", "abc");
    /// // byte offset 0 → (line 0, character 0)
    /// // byte offset 3 → (line 0, character 3)
    /// ```
    fn utf16_position(&self, offset: usize) -> SourcePosition {
        if self.text.is_empty() {
            return SourcePosition::new(0, 0);
        }

        let offset = self.clamp_to_char_boundary(offset.min(self.text.len()));
        let line = self
            .line_starts
            .partition_point(|line_start| *line_start <= offset)
            .saturating_sub(1);
        let line_start = self.line_starts[line];
        let character = match self.checkpoint(line_start, offset, usize::MAX) {
            Some(point) => point.column + self.text[point.byte..offset].encode_utf16().count(),
            None => offset - line_start,
        };
        SourcePosition::new(line, character)
    }

    /// Walk backward from `offset` until a valid UTF-8 character boundary is found.
    ///
    /// This is necessary because the LSP protocol works in byte offsets that may
    /// point into the middle of a multi-byte character. The returned offset is
    /// always ≤ the input offset.
    ///
    /// **Panic safety:** `offset` 0 is already a valid char boundary (Rust
    /// guarantees `is_char_boundary(0) == true`), so the loop always terminates.
    /// However, if offset ≥ text.len(), it was clamped in `utf16_position` first,
    /// so this function only sees in-bounds offsets.
    ///
    /// ```ignore
    /// // For "é" (U+00E9, 2 UTF-8 bytes: 0xC3 0xA9):
    /// //   clamp_to_char_boundary(1) → 0  (walks back from byte 1 to byte 0)
    /// //   clamp_to_char_boundary(2) → 2  (already a boundary)
    /// ```
    fn clamp_to_char_boundary(&self, mut offset: usize) -> usize {
        while offset > 0 && !self.text.is_char_boundary(offset) {
            offset = offset.saturating_sub(1);
        }
        offset
    }

    fn line_end(&self, line: usize) -> usize {
        let next_line_start = self.line_starts.get(line.saturating_add(1)).copied();
        next_line_start
            .map(|start| start.saturating_sub(1))
            .unwrap_or_else(|| self.text.len())
    }

    // Columns restart on each line. Include all earlier lines in the
    // partition, then discard a match from an earlier line (ASCII case).
    fn checkpoint(
        &self,
        line_start: usize,
        byte_limit: usize,
        column_limit: usize,
    ) -> Option<&Utf16Checkpoint> {
        let end = self.checkpoints.partition_point(|point| {
            point.byte < line_start || (point.byte <= byte_limit && point.column <= column_limit)
        });
        self.checkpoints[..end]
            .last()
            .filter(|point| point.byte >= line_start)
    }

    fn line_index(text: &str) -> (Box<[usize]>, Box<[Utf16Checkpoint]>) {
        let mut starts = Vec::new();
        let mut checkpoints = Vec::new();
        let mut start = 0;
        for line in text.split('\n') {
            starts.push(start);
            if !line.is_ascii() {
                let mut next = 0;
                let mut column = 0;
                for (byte, ch) in line.char_indices() {
                    if byte >= next {
                        checkpoints.push(Utf16Checkpoint {
                            byte: start + byte,
                            column,
                        });
                        next = byte + UTF16_STRIDE;
                    }
                    column += ch.len_utf16();
                }
            }
            start += line.len() + 1;
        }
        (starts.into_boxed_slice(), checkpoints.into_boxed_slice())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn new() -> Self {
        Self { files: Vec::new() }
    }

    pub fn add_file(&mut self, uri: impl Into<String>, text: impl Into<String>) -> SourceId {
        let id = SourceId::new(self.files.len());
        self.files.push(SourceFile::new(id, uri, text));
        id
    }

    /// Register an immutable, distributable source bundled with the compiler.
    /// The live URI is used for edits and diagnostics. The artifact URI must
    /// identify these exact bytes across sessions, independently of extraction.
    pub fn add_embedded_file(
        &mut self,
        uri: impl Into<String>,
        artifact_uri: impl Into<String>,
        text: &'static str,
    ) -> SourceId {
        let id = SourceId::new(self.files.len());
        let mut file = SourceFile::new(id, uri, text);
        file.embedded_uri = Some(artifact_uri.into().into_boxed_str());
        self.files.push(file);
        id
    }

    pub fn file(&self, id: SourceId) -> Option<&SourceFile> {
        if id.is_unknown() {
            return None;
        }
        self.files.get(id.get())
    }

    pub fn files(&self) -> &[SourceFile] {
        &self.files
    }

    pub fn utf16_range(&self, span: Span) -> Option<SourceRange> {
        self.file(span.source)?.utf16_range(span)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SourcePosition {
    pub line: usize,
    pub character: usize,
}

impl SourcePosition {
    pub fn new(line: usize, character: usize) -> Self {
        Self { line, character }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SourceRange {
    pub start: SourcePosition,
    pub end: SourcePosition,
}

impl SourceRange {
    pub fn new(start: SourcePosition, end: SourcePosition) -> Self {
        Self { start, end }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Diagnostic {
    pub span: Span,
    pub severity: DiagnosticSeverity,
    pub code: Option<String>,
    pub source: Option<String>,
    pub message: String,
    pub related: Vec<DiagnosticRelatedInfo>,
}

impl Diagnostic {
    pub fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            severity: DiagnosticSeverity::Error,
            code: None,
            source: Some("syl".to_string()),
            message: message.into(),
            related: Vec::new(),
        }
    }

    pub fn with_severity(mut self, severity: DiagnosticSeverity) -> Self {
        self.severity = severity;
        self
    }

    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    pub fn with_related(mut self, related: DiagnosticRelatedInfo) -> Self {
        self.related.push(related);
        self
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}..{}: {}",
            self.span.start, self.span.end, self.message
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Information,
    Hint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DiagnosticRelatedInfo {
    pub span: Span,
    pub message: String,
}

impl DiagnosticRelatedInfo {
    pub fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
        }
    }
}

#[cfg(test)]
mod tests;
