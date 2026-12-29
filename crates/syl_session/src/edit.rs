//! Derive a reviewable deletion from an immutable snapshot. This module
//! never opens or edits a file, and never trusts client-supplied diagnostics.
use crate::{AnalysisFile, AnalysisSnapshot, CancellationToken, DocumentUri, ProjectError};
use serde::{Serialize, Serializer};
use sha2::{Digest, Sha256};
use syl_span::{DiagnosticSeverity, SourceFile, SourceRange, Span};
use syl_syntax::{Expr, Item, ParamDirection, Stmt};

const CODE: &str = "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER";
const MAX_DRIVE_BYTES: usize = 4096;

/// A proposed source change, not permission to apply it. The serialized
/// form carries the original document version (zero for disk), input and
/// output digests, byte offsets and zero-based UTF-16 ranges. Recompute it
/// before use and verify the staged design against a relevant test plan.
#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct DiagnosticEdit {
    schema_version: u32,
    kind: &'static str,
    code: &'static str,
    requires: &'static [&'static str],
    uri: String,
    document_version: u64,
    workspace_sha256: String,
    source_sha256: String,
    edited_sha256: String,
    module: Vec<String>,
    output: String,
    primary: Location,
    previous: Location,
    remove: Location,
    expected_text: String,
    new_text: &'static str,
    #[serde(skip)]
    preview: String,
}

impl DiagnosticEdit {
    /// URI of the one source file affected by the proposal.
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// Zero-based UTF-16 range of the compiler's primary diagnostic.
    pub fn diagnostic_range(&self) -> SourceRange {
        self.primary.range
    }

    /// Canonical module path and the output that verification must observe.
    pub fn target(&self) -> (&[String], &str) {
        (&self.module, &self.output)
    }

    /// Full proposed file contents for an isolated analysis overlay.
    pub fn preview(&self) -> &str {
        &self.preview
    }
}

#[derive(Debug, Serialize)]
struct Location {
    byte_start: usize,
    byte_end: usize,
    #[serde(serialize_with = "serialize_range")]
    range: SourceRange,
}

fn serialize_range<S: Serializer>(range: &SourceRange, serializer: S) -> Result<S::Ok, S::Error> {
    serde_json::json!({
        "start": {"line": range.start.line, "character": range.start.character},
        "end": {"line": range.end.line, "character": range.end.character},
    })
    .serialize(serializer)
}

impl Location {
    fn new(file: &SourceFile, span: Span) -> Option<Self> {
        Some(Self {
            byte_start: span.start,
            byte_end: span.end,
            range: file.utf16_range(span)?,
        })
    }
}

impl AnalysisSnapshot {
    /// At most one deterministic candidate for a single compiler error.
    /// Parse errors, mixed diagnostics and ambiguous drivers yield no edit.
    pub fn diagnostic_edit(
        &self,
        token: &CancellationToken,
    ) -> Result<Option<DiagnosticEdit>, ProjectError> {
        if token.is_cancelled() {
            return Err(ProjectError::Cancelled);
        }
        if !self.diagnostics().is_empty()
            || !self.hir_diagnostics_with_token(token)?.is_empty()
            || !self.tir_diagnostics_with_token(token)?.is_empty()
        {
            return Ok(None);
        }
        let [issue] = self.elaboration_diagnostics_with_token(token)? else {
            return Ok(None);
        };
        if issue.severity != DiagnosticSeverity::Error || issue.code.as_deref() != Some(CODE) {
            return Ok(None);
        }
        let [first, second] = issue.related.as_slice() else {
            return Ok(None);
        };
        if second.span != issue.span || first.span.source != issue.span.source {
            return Ok(None);
        }
        let Some(file) = self
            .files()
            .iter()
            .find(|f| f.source_id() == issue.span.source)
        else {
            return Ok(None);
        };
        let Some(source) = self.source_map().file(file.source_id()) else {
            return Ok(None);
        };
        let Some(mut edit) = duplicate_drive(file, source, first.span, issue.span) else {
            return Ok(None);
        };
        edit.workspace_sha256 = self.content_digest(token)?;
        Ok(Some(edit))
    }
}

fn duplicate_drive(
    file: &AnalysisFile,
    source: &SourceFile,
    previous: Span,
    primary: Span,
) -> Option<DiagnosticEdit> {
    // The diagnostic can also refer to instance ports, slices, generated
    // branches or a dependency. Only direct, unconditional output drives
    // in an ordinary file are candidates.
    let path = file.path()?;
    if path.extension()? != "syl"
        || file.uri() != &DocumentUri::from_file_path(path)
        || source.embedded_text().is_some()
        || file.module_path().first().is_some_and(|name| name == "std")
    {
        return None;
    }
    let text = source.text();
    let remove = line(text, primary)?;
    let keep = line(text, previous)?;
    if remove.start != keep.end
        || text.get(remove.start..remove.end)? != text.get(keep.start..keep.end)?
    {
        return None;
    }
    let (cell, output) = output_pair(file, previous, primary)?;
    let mut preview = text.to_owned();
    preview.replace_range(remove.start..remove.end, "");
    let mut module = file.module_path().to_vec();
    module.push(cell.to_owned());
    Some(DiagnosticEdit {
        schema_version: 1,
        kind: "remove_duplicate_output_drive",
        code: CODE,
        requires: &[
            "unchanged_document_version",
            "unchanged_source_and_workspace",
            "single_error",
            "adjacent_identical_output_drives",
            "writable_unlinked_workspace_file",
            "clean_recheck",
            "passing_plan_observing_output",
        ],
        uri: file.uri_str().to_owned(),
        document_version: file.version().get(),
        workspace_sha256: String::new(),
        source_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
        edited_sha256: format!("{:x}", Sha256::digest(preview.as_bytes())),
        module,
        output: output.to_owned(),
        primary: Location::new(source, primary)?,
        previous: Location::new(source, previous)?,
        remove: Location::new(source, remove)?,
        expected_text: text.get(remove.start..remove.end)?.to_owned(),
        new_text: "",
        preview,
    })
}

// Preserve comments and surrounding code. The replacement includes one line
// terminator, including both bytes of CRLF when present.
fn line(text: &str, span: Span) -> Option<Span> {
    let start = text.get(..span.start)?.rfind('\n').map_or(0, |i| i + 1);
    let end = span
        .end
        .checked_add(text.get(span.end..)?.find('\n')? + 1)?;
    if end.checked_sub(start)? > MAX_DRIVE_BYTES {
        return None;
    }
    let body = text.get(span.start..span.end)?;
    if !text
        .get(start..span.start)?
        .trim_matches([' ', '\t'])
        .is_empty()
        || !text
            .get(span.end..end - 1)?
            .trim_matches([' ', '\t', '\r'])
            .is_empty()
        || body.contains(['\n', '\r'])
        || body.contains("//")
        || body.contains("/*")
    {
        return None;
    }
    Some(Span::new_in(span.source, start, end))
}

fn output_pair(file: &AnalysisFile, previous: Span, primary: Span) -> Option<(&str, &str)> {
    for item in &file.ast().items {
        let Item::Cell(cell) = item else { continue };
        for pair in cell.body.stmts.windows(2) {
            let [
                Stmt::Drive { span: first, .. },
                Stmt::Drive {
                    target: Expr::Ident(output, _),
                    value,
                    span: second,
                },
            ] = pair
            else {
                continue;
            };
            if *first == previous
                && *second == primary
                && cell
                    .ports
                    .iter()
                    .any(|port| port.name == *output && port.dir == ParamDirection::Out)
                && pure_expression(value)
            {
                return Some((&cell.name, output));
            }
        }
    }
    None
}

// Identical text is insufficient for calls, placements, or nested blocks
// that could create hardware or have independent state.
fn pure_expression(expr: &Expr) -> bool {
    match expr {
        Expr::Ident(..) | Expr::Int(..) => true,
        Expr::Unary { expr, .. } | Expr::Group(expr, _) => pure_expression(expr),
        Expr::Binary { left, right, .. } => pure_expression(left) && pure_expression(right),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
