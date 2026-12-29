//! Stateless continuations. The snapshot and query bind an offset to the same
//! ordered inputs on every request, even across separate CLI invocations.
use super::{
    Bindings, FocusedInspection, HardwareError, HardwareIndex, InspectOptions, ParamValue, Result,
    check, project_error,
};
use crate::{AnalysisSnapshot, CancellationToken, DocumentOrigin, DocumentUri};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::ops::Range;
use syl_span::SourcePosition;

/// Maximum entries per candidate or direct dependency page.
pub const MAX_PAGE_SIZE: usize = 256;

/// Pass the returned cursor unchanged with the same query and size. An absent
/// cursor requests the first page. Unpaged inspections do not impose this size.
#[derive(Clone, Copy, Debug)]
pub struct PageRequest<'a> {
    pub size: usize,
    pub cursor: Option<&'a str>,
}

/// Position of a contiguous slice in a stable, ordered result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct PageInfo {
    /// Version of the specialized inputs. Shared across different selections.
    pub snapshot: String,
    pub offset: usize,
    pub total: usize,
    /// Only the last page has no continuation.
    pub next: Option<String>,
}

/// Dependencies are ordered as all drivers followed by all consumers. The
/// signal arrays contain only this page's slice, but both counts are global.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct DependencyPage {
    #[serde(flatten)]
    pub info: PageInfo,
    pub drivers: usize,
    pub consumers: usize,
}

/// Source context of an interactive request. A position selects the
/// declaration under the cursor. Without a position pass an exact signal ID.
#[derive(Clone, Copy, Debug)]
pub struct DocumentTarget<'a> {
    pub uri: &'a DocumentUri,
    pub position: Option<SourcePosition>,
}

/// A unique hit returns a paged signal. Multiple hits return a page of exact
/// IDs to choose from. An empty candidate list indicates a cursor miss.
#[derive(Debug)]
#[non_exhaustive]
pub enum DocumentPage {
    Candidates {
        candidates: Vec<String>,
        page: PageInfo,
    },
    Inspection(Box<FocusedInspection>),
}

impl HardwareIndex {
    /// Inspect one signal, describing only the requested slice of its direct
    /// dependencies. Path enumeration keeps its independent limits.
    pub fn inspect_focused_page(
        &self,
        options: &InspectOptions,
        page: PageRequest<'_>,
        token: &CancellationToken,
    ) -> Result<FocusedInspection> {
        check(token)?;
        let window = Window::new(&self.page_snapshot, options, None, None, page)?;
        self.focused(options, Some(window), token)
    }

    /// Page an explicit signal or a zero-based UTF-16 cursor query. Keep the
    /// same position for all pages of a unique hit. Start a new query without
    /// a cursor when switching from a candidate list to an exact signal ID.
    pub fn inspect_document_page(
        &self,
        target: DocumentTarget<'_>,
        options: &InspectOptions,
        page: PageRequest<'_>,
        token: &CancellationToken,
    ) -> Result<DocumentPage> {
        check(token)?;
        let DocumentTarget { uri, position } = target;
        let window = Window::new(&self.page_snapshot, options, Some(uri), position, page)?;
        let mut options = options.clone();
        if let Some(position) = position {
            if options.signal.is_some() {
                return Err(HardwareError::InvalidDesign(
                    "choose either a signal or a position".into(),
                ));
            }
            self.selection(&options, token)?;
            let ids = self.signals_at(uri, position);
            check(token)?;
            if let [id] = ids.as_slice() {
                options.signal = Some((*id).to_owned());
            } else {
                let (range, page) = window.slice(ids.len())?;
                let candidates = ids[range].iter().map(|id| (*id).to_owned()).collect();
                check(token)?;
                return Ok(DocumentPage::Candidates { candidates, page });
            }
        }
        self.focused(&options, Some(window), token)
            .map(|report| DocumentPage::Inspection(Box::new(report)))
    }
}

pub(super) fn snapshot_id(
    snapshot: &AnalysisSnapshot,
    anchor: Option<&DocumentUri>,
    top: &str,
    bindings: &Bindings,
    token: &CancellationToken,
) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"syl.inspect.snapshot.v2");
    hash.update(snapshot.content_digest(token).map_err(project_error)?);
    field(&mut hash, anchor.map_or("", DocumentUri::as_str));
    field(&mut hash, top);
    number(&mut hash, bindings.len());
    for (key, value) in bindings {
        field(&mut hash, key);
        match value {
            ParamValue::Nat(n) => {
                hash.update([0]);
                hash.update(n.to_le_bytes());
            }
            ParamValue::Bool(b) => hash.update([1, u8::from(*b)]),
        }
    }
    // The same bytes can be published under a fresh document version.
    let mut overlays = snapshot
        .files()
        .iter()
        .filter(|file| file.origin() == &DocumentOrigin::Overlay)
        .map(|file| (file.uri_str(), file.version().get()))
        .collect::<Vec<_>>();
    overlays.sort_unstable();
    for (uri, version) in overlays {
        check(token)?;
        field(&mut hash, uri);
        hash.update(version.to_le_bytes());
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn field(hash: &mut Sha256, value: &str) {
    number(hash, value.len());
    hash.update(value.as_bytes());
}

fn number(hash: &mut Sha256, value: usize) {
    hash.update((value as u64).to_le_bytes());
}

pub(super) struct Window {
    snapshot: String,
    offset: usize,
    size: usize,
    query: Sha256,
}

impl Window {
    fn new(
        snapshot: &str,
        options: &InspectOptions,
        uri: Option<&DocumentUri>,
        position: Option<SourcePosition>,
        page: PageRequest<'_>,
    ) -> Result<Self> {
        if !(1..=MAX_PAGE_SIZE).contains(&page.size) {
            return Err(HardwareError::InvalidLimit {
                name: "page_size",
                max: MAX_PAGE_SIZE,
            });
        }
        let mut query = Sha256::new();
        query.update(b"syl.inspect.page.v2");
        field(&mut query, snapshot);
        field(&mut query, uri.map_or("", DocumentUri::as_str));
        if let Some(position) = position {
            query.update([1]);
            number(&mut query, position.line);
            number(&mut query, position.character);
        } else {
            query.update([0]);
            field(&mut query, options.signal.as_deref().unwrap_or_default());
        }
        number(&mut query, options.max_depth);
        number(&mut query, options.max_paths);
        number(&mut query, page.size);
        let mut window = Self {
            snapshot: snapshot.to_owned(),
            offset: 0,
            size: page.size,
            query,
        };
        if let Some(cursor) = page.cursor {
            let offset = parse_offset(cursor)?;
            if cursor != window.cursor(offset) {
                return Err(HardwareError::StaleCursor);
            }
            window.offset = offset;
        }
        Ok(window)
    }

    fn cursor(&self, offset: usize) -> String {
        let mut hash = self.query.clone();
        number(&mut hash, offset);
        format!("{offset}.{:x}", hash.finalize())
    }

    pub(super) fn slice(self, total: usize) -> Result<(Range<usize>, PageInfo)> {
        if self.offset != 0 && self.offset >= total {
            return Err(HardwareError::StaleCursor);
        }
        let end = self.offset.saturating_add(self.size).min(total);
        let next = (end < total).then(|| self.cursor(end));
        Ok((
            self.offset..end,
            PageInfo {
                snapshot: self.snapshot,
                offset: self.offset,
                total,
                next,
            },
        ))
    }
}

fn parse_offset(cursor: &str) -> Result<usize> {
    if cursor.len() > 85 {
        return Err(HardwareError::InvalidCursor);
    }
    let (offset, checksum) = cursor.split_once('.').ok_or(HardwareError::InvalidCursor)?;
    if offset.starts_with('0')
        || !offset.bytes().all(|b| b.is_ascii_digit())
        || checksum.len() != 64
        || !checksum
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(HardwareError::InvalidCursor);
    }
    offset.parse().map_err(|_| HardwareError::InvalidCursor)
}
