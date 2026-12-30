//! Input publication. The host keeps one Salsa database and advances it in
//! place, so declaration memos survive a new snapshot. A snapshot copies the
//! inputs it published and, once those inputs move, answers from that copy.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Mutex, RwLock, Weak};

use salsa::Setter;
use syl_sema::OpaqueSummaryTable;

use super::{FileSpec, ParsedFileOutput, RevisionInput, SourceFileInput, SylDatabase, parsed_file};
use crate::{ProjectError, manifest::ImportScope};

pub(crate) struct Generation {
    pub(crate) db: SylDatabase,
    pub(crate) revision: RevisionInput,
    pub(crate) generation_id: u64,
    inputs: BTreeMap<String, SourceFileInput>,
    // This host still owns every parsed file and its incremental database.
    // Only initial snapshots can read memos from an identical live peer.
    peer: Option<(Weak<Publication>, u64)>,
}

impl fmt::Debug for Generation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Generation")
            .field("generation_id", &self.generation_id)
            .field("input_count", &self.inputs.len())
            .finish_non_exhaustive()
    }
}

impl Generation {
    fn new() -> Self {
        let db = SylDatabase::new();
        let revision = RevisionInput::new(&db, Vec::new(), OpaqueSummaryTable::new());
        Self {
            db,
            revision,
            generation_id: 0,
            inputs: BTreeMap::new(),
            peer: None,
        }
    }

    pub(crate) fn read_peer(&self) -> Option<ReadPeer> {
        let (source, expected) = self.peer.as_ref()?;
        let source = source.upgrade()?;
        if lock(&source.current).generation_id != *expected {
            return None;
        }
        Some(ReadPeer {
            generation: Arc::clone(&source.current),
            inflight: Arc::clone(&source.inflight),
            id: *expected,
        })
    }

    // Compare every Salsa input in publication order, never the per-database ids.
    fn same_inputs(&self, other: &Self) -> bool {
        let (left, right) = (&self.db, &other.db);
        let files = self.revision.files(left);
        let peers = other.revision.files(right);
        files.len() == peers.len()
            && self.revision.opaque(left) == other.revision.opaque(right)
            && files.iter().zip(peers).all(|(a, b)| {
                a.uri(left) == b.uri(right)
                    && a.version(left) == b.version(right)
                    && a.source_id(left) == b.source_id(right)
                    && a.module_path(left) == b.module_path(right)
                    && a.scope(left) == b.scope(right)
                    && a.text(left) == b.text(right)
            })
    }

    pub(crate) fn from_specs(specs: &[FileSpec], opaque: &OpaqueSummaryTable) -> Self {
        let mut generation = Self::new();
        let mut staging = PublishStaging::new(&mut generation);
        for spec in specs {
            let input = staging.stage(spec);
            staging.bind_imports(input, &spec.scope);
        }
        staging.finish(opaque);
        generation
    }
}

/// One discovery pass holds exclusive access to the host generation. Invalidate
/// old snapshots before the first mutation, even if discovery later fails.
pub(crate) struct PublishStaging<'a> {
    generation: &'a mut Generation,
    changed: bool,
    seen: BTreeSet<String>,
    ids: Vec<SourceFileInput>,
}

impl<'a> PublishStaging<'a> {
    fn new(generation: &'a mut Generation) -> Self {
        Self {
            generation,
            changed: false,
            seen: BTreeSet::new(),
            ids: Vec::new(),
        }
    }

    fn mark_changed(&mut self) {
        if !self.changed {
            self.generation.peer = None;
            self.generation.generation_id += 1;
            self.changed = true;
        }
    }

    fn stage(&mut self, spec: &FileSpec) -> SourceFileInput {
        let input = if let Some(existing) = self.generation.inputs.get(&spec.uri).copied() {
            let db = &self.generation.db;
            let text_changed = existing.text(db) != &spec.text;
            let source_changed = *existing.source_id(db) != spec.source_id;
            let module_changed = existing.module_path(db) != &spec.module_path;
            let version_changed = *existing.version(db) != spec.version;
            if text_changed || source_changed || module_changed || version_changed {
                self.mark_changed();
                let db = &mut self.generation.db;
                if text_changed {
                    existing.set_text(db).to(spec.text.clone());
                }
                if source_changed {
                    existing.set_source_id(db).to(spec.source_id);
                }
                if module_changed {
                    existing.set_module_path(db).to(spec.module_path.clone());
                }
                if version_changed {
                    existing.set_version(db).to(spec.version);
                }
            }
            existing
        } else {
            self.mark_changed();
            let created = SourceFileInput::new(
                &self.generation.db,
                spec.uri.clone(),
                spec.text.clone(),
                spec.source_id,
                spec.module_path.clone(),
                spec.scope.clone(),
                spec.version,
            );
            self.generation.inputs.insert(spec.uri.clone(), created);
            created
        };
        if self.seen.insert(spec.uri.clone()) {
            self.ids.push(input);
        }
        input
    }

    pub(crate) fn stage_and_parse(
        &mut self,
        spec: &FileSpec,
    ) -> (SourceFileInput, Arc<ParsedFileOutput>) {
        let input = self.stage(spec);
        (input, Arc::clone(parsed_file(&self.generation.db, input)))
    }

    // Import roots are resolved after parsing. Compare the final bindings once
    // so reloading an unchanged project leaves the semantic memo intact.
    pub(crate) fn bind_imports(&mut self, input: SourceFileInput, scope: &ImportScope) {
        if input.scope(&self.generation.db) != scope {
            self.mark_changed();
            input.set_scope(&mut self.generation.db).to(scope.clone());
        }
    }

    fn finish(mut self, opaque: &OpaqueSummaryTable) {
        let files_changed = self.generation.revision.files(&self.generation.db) != &self.ids;
        let opaque_changed = self.generation.revision.opaque(&self.generation.db) != opaque;
        let removed = self.generation.inputs.len() != self.seen.len();
        if files_changed || opaque_changed || removed {
            self.mark_changed();
        }
        let generation = &mut self.generation;
        generation.inputs.retain(|uri, _| self.seen.contains(uri));
        if files_changed {
            generation
                .revision
                .set_files(&mut generation.db)
                .to(self.ids);
        }
        if opaque_changed {
            generation
                .revision
                .set_opaque(&mut generation.db)
                .to(opaque.clone());
        }
    }
}

// Multiple fresh hosts loading the same workspace can use the same read-only
// Salsa generation. Each host still discovers its own files and bindings.
// A weak slot retains no project data after the last host leaves. Only the
// latest initial publication on this thread is a sharing candidate.
thread_local! {
    static LAST_PUBLICATION: RefCell<Weak<Publication>> = const { RefCell::new(Weak::new()) };
}

pub(crate) struct ReadPeer {
    pub(crate) generation: Arc<Mutex<Generation>>,
    pub(crate) inflight: Arc<RwLock<()>>,
    pub(crate) id: u64,
}

struct Publication {
    current: Arc<Mutex<Generation>>,
    /// Held for the whole query. Publish takes the write side.
    inflight: Arc<RwLock<()>>,
}

pub(crate) struct QueryStore {
    local: Arc<Publication>,
}

impl fmt::Debug for QueryStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("QueryStore").finish_non_exhaustive()
    }
}

impl QueryStore {
    pub(crate) fn new() -> Self {
        Self {
            local: Arc::new(Publication {
                current: Arc::new(Mutex::new(Generation::new())),
                inflight: Arc::new(RwLock::new(())),
            }),
        }
    }

    pub(crate) fn generation(&self) -> Arc<Mutex<Generation>> {
        Arc::clone(&self.local.current)
    }

    pub(crate) fn inflight(&self) -> Arc<RwLock<()>> {
        Arc::clone(&self.local.inflight)
    }

    pub(crate) fn resolve_and_publish<R>(
        &mut self,
        opaque: &OpaqueSummaryTable,
        build: impl FnOnce(&mut PublishStaging<'_>) -> Result<R, ProjectError>,
    ) -> Result<R, ProjectError> {
        let _inflight = self
            .local
            .inflight
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut current = lock(&self.local.current);
        let first = current.generation_id == 0;
        let mut staging = PublishStaging::new(&mut current);
        let resolved = build(&mut staging)?;
        staging.finish(opaque);
        if first && current.generation_id != 0 {
            // Only a new database can acquire a peer, and a borrower never
            // enters the slot. Locks therefore follow a strict creation order.
            LAST_PUBLICATION.with(|slot| {
                if let Some(previous) = slot.borrow().upgrade() {
                    let prior = lock(&previous.current);
                    // A newly loaded host must not adopt incremental memos
                    // from a peer that has already edited its project.
                    if current.generation_id == prior.generation_id && current.same_inputs(&prior) {
                        current.peer = Some((Arc::downgrade(&previous), prior.generation_id));
                        return;
                    }
                }
                *slot.borrow_mut() = Arc::downgrade(&self.local);
            });
        }
        Ok(resolved)
    }
}

fn lock(generation: &Mutex<Generation>) -> std::sync::MutexGuard<'_, Generation> {
    generation
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
