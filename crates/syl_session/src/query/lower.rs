//! HIR assembly and contract reads for the tracked queries in the parent module.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use syl_sema::{
    ContractProvider, DeclarationContract, HardwareContract, HirAnalysisOutput, SemanticSourceFile,
    StageOutput, SymbolKey, SymbolKind, TirAnalysis,
};
use syl_syntax::{AstFile, Item};

use super::{
    RevisionInput, SignatureItem, SourceFileInput, SymbolId, UnitId, declaration_contract,
    file_contracts, hardware_contract, intern_symbol,
};
use crate::query::SylDb;
use syl_span::{Diagnostic, DiagnosticRelatedInfo, SourceId, Span};

pub(super) fn diagnostics_from(
    hir: &HirAnalysisOutput,
    tir: &syl_sema::StageOutput<syl_sema::TirAnalysis>,
    elaboration: Option<&syl_elab::ElaborationOutput>,
) -> Vec<syl_span::Diagnostic> {
    if !hir.diagnostics().is_empty() {
        return hir.diagnostics().to_vec();
    }
    if !tir.diagnostics().is_empty() {
        return tir.diagnostics().to_vec();
    }
    elaboration
        .map(|output| output.diagnostics().to_vec())
        .unwrap_or_default()
}

/// One owner returns that owner's HIR. Several owners are remapped by `SymbolKey`
/// into the aggregate arena; the package façade does not lower the files again.
pub(super) fn analysis_for_symbols<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbols: &[SymbolId<'db>],
) -> Arc<HirAnalysisOutput> {
    let extra = duplicate_module_diagnostics(db, revision).clone();
    if let [symbol] = symbols {
        let hir = Arc::clone(super::anchors::located_hir(db, revision, *symbol));
        if extra.is_empty() {
            return hir;
        }
        return Arc::new(
            syl_sema::aggregate_owner_hir(&[(key_from_symbol(db, *symbol), hir.as_ref())])
                .with_extra_diagnostics(extra),
        );
    }
    let owners = symbols
        .iter()
        .copied()
        .map(|symbol| {
            (
                key_from_symbol(db, symbol),
                Arc::clone(super::anchors::located_hir(db, revision, symbol)),
            )
        })
        .collect::<Vec<_>>();
    let refs = owners
        .iter()
        .map(|(key, hir)| (key.clone(), hir.as_ref()))
        .collect::<Vec<_>>();
    Arc::new(syl_sema::aggregate_owner_hir(&refs).with_extra_diagnostics(extra))
}

pub(super) fn tir_for_symbols<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    symbols: &[SymbolId<'db>],
) -> Arc<StageOutput<TirAnalysis>> {
    if let [symbol] = symbols {
        return Arc::clone(super::anchors::located_tir(db, revision, *symbol));
    }
    let owners = symbols
        .iter()
        .copied()
        .map(|symbol| {
            (
                key_from_symbol(db, symbol),
                Arc::clone(super::anchors::located_tir(db, revision, symbol)),
            )
        })
        .collect::<Vec<_>>();
    let refs = owners
        .iter()
        .map(|(key, tir)| (key.clone(), tir.as_ref()))
        .collect::<Vec<_>>();
    Arc::new(syl_sema::aggregate_owner_tir(&refs))
}

pub(super) fn hir_from_sources(
    db: &dyn SylDb,
    revision: RevisionInput,
    files: &[(Vec<String>, AstFile)],
) -> HirAnalysisOutput {
    let contracts = QueryContracts { db, revision };
    let sources = files
        .iter()
        .map(|(module, ast)| SemanticSourceFile::new(module.clone(), ast))
        .collect();
    super::SemanticSession::new_sources(sources).resolve_hir_partial_with_contracts(&contracts)
}

struct DemandWalk<'db> {
    seen: BTreeSet<(&'db [String], String)>,
    queue: Vec<(&'db [String], String)>,
    modules: Vec<&'db [String]>,
}

/// Items the owner names, plus the signature closure of those declarations.
///
/// The owner module is one file. A cycle that names the owner again does not
/// append a second stub of that module.
pub(super) fn demanded_files(
    db: &dyn SylDb,
    revision: RevisionInput,
    owner_file: SourceFileInput,
    owner: SymbolId,
    owner_item: &Item,
) -> Vec<(Vec<String>, AstFile)> {
    let mut resolver = DemandResolver::new(db, revision);
    resolver.seed(owner_file, owner, owner_item);
    resolver.resolve(!matches!(owner_item, Item::Use(_)));
    // A hardware width can depend on the result of a const function. A
    // signature alone cannot prove that two such widths are equal.
    if matches!(
        owner_item,
        Item::Cell(_) | Item::Map(_) | Item::ExternCell(_)
    ) {
        resolver.expand_companion_bodies(owner, true);
    }
    resolver.assemble_files(owner, owner_item)
}

/// Full bodies elaboration must read, beyond this owner's own item.
///
/// Functions and maps are evaluated while lowering this owner. An `inplace`
/// cell is expanded into this module, so its body is an input. A `place`d
/// cell is a separate module and is not a companion.
pub(super) fn elab_companions<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    owner_file: SourceFileInput,
    owner: SymbolId<'db>,
    owner_item: &Item,
) -> Vec<SymbolId<'db>> {
    let mut resolver = DemandResolver::new(db, revision);
    resolver.seed(owner_file, owner, owner_item);
    resolver
        .inplace
        .extend(super::refs::inplace_callees(owner_item));
    resolver.resolve(true);
    resolver.expand_companion_bodies(owner, false);
    resolver.companions(owner)
}

/// Resolves the declaration and body closure needed by one owner query.
///
/// The resolver owns both the work queue and the companion scan state. Keeping
/// these together makes the traversal phases explicit: seed, resolve names,
/// then (when elaborating) expand the bodies of the selected companions.
struct DemandResolver<'db> {
    db: &'db dyn SylDb,
    revision: RevisionInput,
    owner_module: &'db [String],
    walk: DemandWalk<'db>,
    inplace: BTreeSet<String>,
    scanned: HashSet<SymbolKey>,
    observer_cells: HashSet<SymbolKey>,
    reads_constants: bool,
}

impl<'db> DemandResolver<'db> {
    fn new(db: &'db dyn SylDb, revision: RevisionInput) -> Self {
        Self {
            db,
            revision,
            owner_module: &[],
            walk: DemandWalk {
                seen: BTreeSet::new(),
                queue: Vec::new(),
                modules: Vec::new(),
            },
            inplace: BTreeSet::new(),
            scanned: HashSet::new(),
            observer_cells: HashSet::new(),
            reads_constants: false,
        }
    }

    fn seed(&mut self, owner_file: SourceFileInput, owner: SymbolId<'db>, owner_item: &Item) {
        self.owner_module = owner.module(self.db);
        if matches!(owner_item, Item::Use(_)) {
            self.walk.modules.push(self.owner_module);
            let contract = declaration_contract(self.db, self.revision, owner);
            if let Some(path) = contract.use_path.as_ref()
                && let Some(target) = import_module(path)
                && let Some(leaf) = path.last()
                && let Some(target_file) = file_for_module(self.db, self.revision, target)
            {
                let has_def = named_hits(self.db, target_file, leaf)
                    .iter()
                    .any(|hit| !matches!(hit.key.kind, SymbolKind::Use | SymbolKind::Error));
                if has_def {
                    self.demand(target, leaf);
                }
            }
            return;
        }
        self.demand(self.owner_module, owner.name(self.db));
        // Signature stubs omit the owner's static predicates and loop bounds.
        if matches!(owner_item, Item::Cell(_)) {
            self.reads_constants |= super::refs::item_references(owner_item).1;
        }
        let text = super::owner_item_text(self.db, owner_file, owner);
        for name in identifiers(text) {
            self.reads_constants |= name == "const";
            self.demand_if_present(self.owner_module, &name);
        }
    }

    fn resolve(&mut self, demand_owner_uses: bool) {
        loop {
            while let Some((module, name)) = self.walk.queue.pop() {
                self.expand_demand(module, &name);
            }
            if !demand_owner_uses {
                break;
            }
            let before = self.walk.seen.len();
            self.demand_owner_uses();
            if self.walk.seen.len() == before {
                break;
            }
        }
    }

    /// A signature name can be brought into the owner by a `use` whose leaf is
    /// not written in the owner body. Only those uses are read, so an unused
    /// import stays out of the dependency set.
    fn demand_owner_uses(&mut self) {
        let names = self
            .walk
            .seen
            .iter()
            .map(|(_, name)| name.clone())
            .collect::<Vec<_>>();
        for name in names {
            if self.walk.seen.contains(&(self.owner_module, name.clone())) {
                continue;
            }
            let Some(file) = file_for_module(self.db, self.revision, self.owner_module) else {
                continue;
            };
            let has_use = named_hits(self.db, file, &name)
                .iter()
                .any(|hit| matches!(hit.key.kind, SymbolKind::Use));
            if has_use {
                self.demand(self.owner_module, &name);
            }
        }
    }

    fn demand(&mut self, module: &'db [String], name: &str) {
        if !self.walk.seen.insert((module, name.to_string())) {
            return;
        }
        if !self.walk.modules.contains(&module) {
            self.walk.modules.push(module);
        }
        self.walk.queue.push((module, name.to_string()));
    }

    fn demand_if_present(&mut self, module: &'db [String], name: &str) {
        if self.walk.seen.contains(&(module, name.to_string())) {
            return;
        }
        let Some(file) = file_for_module(self.db, self.revision, module) else {
            return;
        };
        if named_hits(self.db, file, name).is_empty() {
            return;
        }
        self.demand(module, name);
    }

    fn expand_demand(&mut self, module: &'db [String], name: &str) {
        let Some(file) = file_for_module(self.db, self.revision, module) else {
            return;
        };
        for hit in named_hits(self.db, file, name) {
            self.reads_constants |= hit.key.kind == SymbolKind::Const;
            let symbol = intern_symbol(self.db, &hit.key);
            let contract = declaration_contract(self.db, self.revision, symbol);
            if let Some(path) = contract.use_path.as_ref() {
                let Some(target) = import_module(path) else {
                    continue;
                };
                let Some(leaf) = path.last() else {
                    continue;
                };
                self.demand(target, leaf);
                continue;
            }
            // Binders (parameter and generic names) are not reads. Type paths
            // and value expressions are. Tokenizing the signature text pulls
            // `const x` through `fn helper(x: nat)`.
            let signature = super::symbol_signature(self.db, self.revision, file, symbol);
            let (references, reads_constants) = super::refs::item_references(&signature.item);
            self.reads_constants |= reads_constants;
            for ident in references {
                self.demand_if_present(module, &ident);
            }
        }
    }

    // Input-only observers must have a visible implementation all the way
    // down, including non-generic child placements. Track exact symbols so
    // unrelated modules with a same-named cell remain independent.
    fn observe_hierarchy(&mut self, module: &'db [String], name: &str) {
        let mut pending = vec![(module, name.to_string())];
        while let Some((module, name)) = pending.pop() {
            let Some(file) = file_for_module(self.db, self.revision, module) else {
                continue;
            };
            for hit in named_hits(self.db, file, &name) {
                if !self.observer_cells.insert(hit.key.clone()) {
                    continue;
                }
                let symbol = intern_symbol(self.db, &hit.key);
                match hit.key.kind {
                    SymbolKind::Use => {
                        let contract = declaration_contract(self.db, self.revision, symbol);
                        if let Some(path) = contract.use_path.as_ref()
                            && let Some(target) = import_module(path)
                            && let Some(leaf) = path.last()
                        {
                            pending.push((target, leaf.clone()));
                        }
                    }
                    SymbolKind::Cell => {
                        let item = super::owner_item(self.db, file, symbol);
                        for child in super::refs::placement_callees(&item.0, false) {
                            pending.push((module, child));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Pull full bodies needed by specialization, observer checks or elaboration.
    fn expand_companion_bodies(&mut self, owner: SymbolId, type_check: bool) {
        loop {
            let mut scanned_new = false;
            let names = self.walk.seen.iter().cloned().collect::<Vec<_>>();
            for (module, name) in names {
                let Some(file) = file_for_module(self.db, self.revision, module) else {
                    continue;
                };
                for hit in named_hits(self.db, file, &name) {
                    let reads_body = match hit.key.kind {
                        SymbolKind::Fn => !type_check || self.reads_constants,
                        SymbolKind::Cell | SymbolKind::Map if type_check => {
                            // Body range obligations depend on actual generic arguments.
                            let symbol = intern_symbol(self.db, &hit.key);
                            let sig = super::symbol_signature(self.db, self.revision, file, symbol);
                            match &sig.item {
                                Item::Cell(c) => {
                                    if !same_symbol(self.db, owner, &hit.key)
                                        && potential_observer(c)
                                    {
                                        self.observe_hierarchy(module, &name);
                                    }
                                    !c.generics.is_empty() || self.observer_cells.contains(&hit.key)
                                }
                                Item::Map(m) => {
                                    !m.generics.is_empty() || m.params.iter().any(view_parameter)
                                }
                                _ => false,
                            }
                        }
                        _ if type_check => false,
                        SymbolKind::Map => true,
                        SymbolKind::Cell | SymbolKind::ExternCell => {
                            self.inplace.contains(&hit.key.name)
                        }
                        _ => false,
                    };
                    if !reads_body {
                        continue;
                    }
                    if !self.scanned.insert(hit.key.clone())
                        || same_symbol(self.db, owner, &hit.key)
                    {
                        continue;
                    }
                    scanned_new = true;
                    let symbol = intern_symbol(self.db, &hit.key);
                    let item = super::owner_item(self.db, file, symbol);
                    let references = if type_check {
                        let (names, reads_constants) = super::refs::item_references(&item.0);
                        self.reads_constants |= reads_constants;
                        names
                    } else {
                        identifiers(super::owner_item_text(self.db, file, symbol))
                    };
                    for ident in references {
                        self.demand_if_present(module, &ident);
                    }
                    for callee in super::refs::inplace_callees(&item.0) {
                        self.inplace.insert(callee.clone());
                        self.demand_if_present(module, &callee);
                    }
                }
            }
            while let Some((module, name)) = self.walk.queue.pop() {
                self.expand_demand(module, &name);
            }
            if !scanned_new {
                break;
            }
        }
    }

    fn companions<'a>(&'a self, owner: SymbolId) -> Vec<SymbolId<'db>> {
        let mut companions = Vec::new();
        let mut seen_ids = HashSet::new();
        for (module, name) in &self.walk.seen {
            let Some(file) = file_for_module(self.db, self.revision, module) else {
                continue;
            };
            for hit in named_hits(self.db, file, name) {
                let include = match hit.key.kind {
                    SymbolKind::Fn | SymbolKind::Map => true,
                    SymbolKind::Cell | SymbolKind::ExternCell => {
                        self.inplace.contains(&hit.key.name)
                    }
                    _ => false,
                };
                if !include || same_symbol(self.db, owner, &hit.key) {
                    continue;
                }
                if seen_ids.insert(hit.key.clone()) {
                    companions.push(intern_symbol(self.db, &hit.key));
                }
            }
        }
        companions
    }

    fn assemble_files(&self, owner: SymbolId, owner_item: &Item) -> Vec<(Vec<String>, AstFile)> {
        let owner_module = owner.module(self.db);
        let mut files = Vec::new();
        for &module in &self.walk.modules {
            let Some(file) = file_for_module(self.db, self.revision, module) else {
                continue;
            };
            let mut hits = Vec::new();
            for (seen_module, name) in &self.walk.seen {
                if *seen_module != module {
                    continue;
                }
                hits.extend(named_hits(self.db, file, name));
            }
            hits.sort_by_key(|hit| hit.index);
            hits.dedup_by_key(|hit| hit.index);
            let mut items = Vec::new();
            let mut included_owner = false;
            for hit in hits {
                let symbol = intern_symbol(self.db, &hit.key);
                if module == owner_module && same_symbol(self.db, owner, &hit.key) {
                    items.push(owner_item.clone());
                    included_owner = true;
                } else if self.scanned.contains(&hit.key) {
                    items.push(super::owner_item(self.db, file, symbol).0.clone());
                } else {
                    items.push(
                        super::symbol_signature(self.db, self.revision, file, symbol)
                            .item
                            .clone(),
                    );
                }
            }
            if module == owner_module && !included_owner {
                items.insert(0, owner_item.clone());
            }
            if items.is_empty() {
                continue;
            }
            let source_id = SourceId::new(*file.source_id(self.db) as usize);
            let doc = super::file_module_doc(self.db, file).clone();
            files.push((
                file.module_path(self.db).clone(),
                AstFile::with_source_doc(source_id, doc, items),
            ));
        }
        files
    }
}

fn potential_observer(cell: &syl_syntax::CallableItem) -> bool {
    use syl_syntax::ParamDirection;
    cell.result.is_none()
        && cell
            .params
            .iter()
            .all(|p| p.dir == Some(ParamDirection::In))
        && cell.params.iter().any(view_parameter)
}

fn view_parameter(param: &syl_syntax::Param) -> bool {
    use syl_syntax::TypeExpr;
    match &param.ty {
        TypeExpr::ViewSelect { .. } => true,
        TypeExpr::Array { elem, .. } => matches!(elem.as_ref(), TypeExpr::ViewSelect { .. }),
        _ => false,
    }
}

fn named_hits(db: &dyn SylDb, file: SourceFileInput, name: &str) -> Vec<super::NamedHit> {
    super::symbol_named(db, file, super::LookupName::new(db, name.to_string()))
        .hits
        .clone()
}

fn identifiers(text: &str) -> Vec<String> {
    text.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .filter(|token| !token.is_empty() && !token.as_bytes()[0].is_ascii_digit())
        .map(str::to_string)
        .collect()
}

pub(super) fn signature_item(
    db: &dyn SylDb,
    revision: RevisionInput,
    file: SourceFileInput,
    symbol: SymbolId,
) -> SignatureItem {
    let item = super::owner_item(db, file, symbol);
    let source = item.0.span().source;
    let ast = AstFile::with_source_doc(source, None, vec![item.0.clone()]);
    let stub = syl_sema::signature_stub_file(&ast);
    let stub_item = stub
        .items
        .into_iter()
        .next()
        .unwrap_or_else(|| item.0.clone());
    let fingerprint = declaration_contract(db, revision, symbol)
        .signature_source
        .clone();
    SignatureItem::new(stub_item, fingerprint)
}

pub(super) fn local_symbols<'db>(
    db: &'db dyn SylDb,
    revision: RevisionInput,
    unit: UnitId<'db>,
) -> Vec<SymbolId<'db>> {
    let local: BTreeSet<&str> = unit.local_uris(db).iter().map(String::as_str).collect();
    let files = revision
        .files(db)
        .iter()
        .copied()
        .filter(|file| local.contains(file.uri(db).as_str()))
        .collect::<Vec<_>>();
    symbols_in_files(db, &files)
}

pub(super) fn symbols_in_files<'db>(
    db: &'db dyn SylDb,
    files: &[SourceFileInput],
) -> Vec<SymbolId<'db>> {
    let mut symbols = Vec::new();
    for file in files {
        let index = super::file_item_index(db, *file);
        for key in &index.keys {
            if matches!(key.kind, SymbolKind::Error) {
                continue;
            }
            symbols.push(intern_symbol(db, key));
        }
    }
    symbols
}

pub(super) fn record_hardware(db: &dyn SylDb, revision: RevisionInput, files: &[SourceFileInput]) {
    let contracts = QueryContracts { db, revision };
    for file in files {
        let index = super::file_item_index(db, *file);
        for key in &index.keys {
            if matches!(
                key.kind,
                SymbolKind::Cell | SymbolKind::Fn | SymbolKind::Map
            ) {
                let _ = contracts.hardware(key);
            }
        }
    }
}

struct QueryContracts<'a> {
    db: &'a dyn SylDb,
    revision: RevisionInput,
}

impl ContractProvider for QueryContracts<'_> {
    fn declaration(&self, key: &SymbolKey) -> Option<DeclarationContract> {
        let symbol = intern_symbol(self.db, key);
        Some(declaration_contract(self.db, self.revision, symbol).clone())
    }

    fn hardware(&self, key: &SymbolKey) -> Option<HardwareContract> {
        let file = file_for_module(self.db, self.revision, &key.module)?;
        let symbol = intern_symbol(self.db, key);
        Some(hardware_contract(self.db, file, symbol).clone())
    }

    fn declarations(&self, module: &[String]) -> Vec<DeclarationContract> {
        let Some(file) = file_for_module(self.db, self.revision, module) else {
            return Vec::new();
        };
        file_contracts(self.db, file)
            .contracts
            .iter()
            .filter_map(|contract| self.declaration(&contract.key))
            .collect()
    }

    fn imported_declaration(&self, module: &[String], name: &str) -> Option<DeclarationContract> {
        let file = file_for_module(self.db, self.revision, module)?;
        // Per-name lookup backdates when that name is unchanged, so an edit to a
        // different item in the module does not dirty this owner.
        let hits = named_hits(self.db, file, name);
        let mut chosen = None;
        for hit in hits {
            let contract = self.declaration(&hit.key)?;
            if contract.signature_source.is_empty() && contract.use_path.is_none() {
                continue;
            }
            if chosen.is_none() {
                chosen = Some(contract);
            }
        }
        chosen
    }
}

fn import_module(path: &[String]) -> Option<&[String]> {
    let module = if path.len() >= 2 {
        &path[..path.len() - 1]
    } else {
        path
    };
    if module.is_empty() {
        None
    } else {
        Some(module)
    }
}

pub(super) fn files_for_uris(
    db: &dyn SylDb,
    revision: RevisionInput,
    uris: &[String],
) -> Vec<SourceFileInput> {
    let wanted: BTreeSet<&str> = uris.iter().map(String::as_str).collect();
    revision
        .files(db)
        .iter()
        .copied()
        .filter(|file| wanted.contains(file.uri(db).as_str()))
        .collect()
}

pub(super) fn file_for_module(
    db: &dyn SylDb,
    revision: RevisionInput,
    module: &[String],
) -> Option<SourceFileInput> {
    modules(db, revision).get(module)?.first().copied()
}

/// The module set changes independently of file contents. Share this index
/// across every name lookup, HIR shard and duplicate check in the revision.
#[salsa::tracked(returns(ref))]
fn modules(db: &dyn SylDb, revision: RevisionInput) -> BTreeMap<Vec<String>, Vec<SourceFileInput>> {
    let mut grouped: BTreeMap<Vec<String>, Vec<SourceFileInput>> = BTreeMap::new();
    for file in revision.files(db) {
        grouped
            .entry(file.module_path(db).clone())
            .or_default()
            .push(*file);
    }
    for files in grouped.values_mut().filter(|files| files.len() > 1) {
        files.sort_by(|a, b| a.uri(db).cmp(b.uri(db)));
        files.dedup_by(|a, b| a.uri(db) == b.uri(db));
    }
    grouped
}

#[salsa::tracked(returns(ref))]
fn duplicate_module_diagnostics(db: &dyn SylDb, revision: RevisionInput) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for (path, files) in modules(db, revision)
        .iter()
        .filter(|(_, files)| files.len() > 1)
    {
        let module = path.join(".");
        let Some((first, rest)) = files.split_first() else {
            continue;
        };
        let first_span = Span::new_in(SourceId::new(*first.source_id(db) as usize), 0, 0);
        for dup in rest {
            let dup_span = Span::new_in(SourceId::new(*dup.source_id(db) as usize), 0, 0);
            diagnostics.push(
                Diagnostic::new(
                    dup_span,
                    format!(
                        "duplicate module path `{module}` mapped by multiple files: `{}` and `{}`",
                        first.uri(db),
                        dup.uri(db)
                    ),
                )
                .with_code("E_DUPLICATE_MODULE_FILE")
                .with_source("syl_session")
                .with_related(DiagnosticRelatedInfo::new(
                    first_span,
                    format!("module `{module}` first mapped here: `{}`", first.uri(db)),
                )),
            );
        }
    }
    diagnostics
}

pub(super) fn same_symbol(db: &dyn SylDb, symbol: SymbolId, key: &SymbolKey) -> bool {
    symbol.module(db) == &key.module
        && *symbol.kind(db) == key.kind
        && symbol.name(db) == &key.name
        && *symbol.discriminator(db) == key.discriminator
}

pub(super) fn key_from_symbol(db: &dyn SylDb, symbol: SymbolId) -> SymbolKey {
    SymbolKey::new(
        symbol.module(db).clone(),
        *symbol.kind(db),
        symbol.name(db).clone(),
        *symbol.discriminator(db),
    )
}

pub(super) fn empty_contract(symbol: SymbolId, db: &dyn SylDb) -> DeclarationContract {
    DeclarationContract::new(key_from_symbol(db, symbol), None, String::new(), None)
}
