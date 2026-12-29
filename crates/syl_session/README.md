# syl_session

## Responsibilities

`syl_session` owns workspace loading, document lifecycle, import resolution, workspace and
package graph snapshots, offline dependency verification, on-demand hardware inspection, and
the private Salsa database that memoizes compiler queries. `WorkspacePackage` is a
workspace-graph node keyed by module path. Rust package boundaries and semantic compilation
units are separate concepts.

The following components manage session state and queries.

- `AnalysisHost` is the public entry point for configuring and updating a session.
- `AnalysisDatabase` publishes snapshots and owns the query database.
- `SessionState` owns mutable inputs, document overlays, opaque summaries, and the revision
  clock.
- `ProjectResolver` applies virtual filesystem (VFS) and import policy. `SnapshotAssembler`
  owns one snapshot build lifecycle.
- `ModulePath` constructs and validates module identity. `PackageClosure` computes transitive
  semantic dependencies.
- `AnalysisSnapshot`, `WorkspaceSnapshot`, `PackageGraph`, and their child records give
  downstream queries an immutable view of the workspace. Salsa tracked functions delegate to
  these components.
- `hardware::HardwareIndex` builds a reusable, protocol-neutral hardware graph over one
  immutable `AnalysisSnapshot` for source, latency, and CDC inspection.

## Inputs

- workspace roots, project configuration (`ProjectConfig`), and VFS access (`Vfs`, `FsVfs`)
- versioned `syl.toml` manifests, `syl.lock` dependency locks, passive IP files, and versioned
  JSON or TOML opaque summary files
- caller-supplied Git transports for explicit lock updates and dependency acquisition
- opened or updated source documents, UTF-16 `TextDocumentEdit` batches, and document versions
- parser, semantic, and elaboration stage crates invoked as orchestration steps

## Outputs

- `AnalysisHost`, `ProjectResolver`, `ProjectManifest`, `DependencyLock`, and configuration
  types
- `ResolvedSnapshot`, `AnalysisSnapshot`, `WorkspaceSnapshot`, `PackageGraph`, and `Project`
- source files, session diagnostics, access to semantic analysis (`hir_analysis` and
  `tir_analysis`), machine-readable opaque summaries, cancellation-aware stage access, and
  final HWIR
- `hardware::HardwareIndex` and serializable `hardware::Inspection` values covering hierarchy,
  signals, `SourceLocation` spans, `Latency`, `Crossing` CDC edges, and bounded
  `CombinationalPath` traces

## Allowed Dependencies

Direct normal workspace dependencies are listed below.

- `syl_syntax`
- `syl_span`
- `syl_sema`
- `syl_elab`
- `syl_hw`

This crate has no direct workspace dev-dependencies.

External dependencies cover Salsa memoization, manifest parsing, SemVer checks, SHA-256
hashing, builders, errors, URIs, and temporary standard library unpacking.

- `salsa`, `salsa-macro-rules`
- `serde`, `serde_json`, `toml`
- `semver`, `sha2`
- `derive_builder`, `thiserror`, `url`, `tempfile`

## Forbidden Dependencies

- `syl_query`
- `syl_lsp`
- `tower-lsp`
- `syl`
- `sylc`

## Allowed Responsibilities

- own workspace and document metadata, versioned manifest loading, offline lock and passive IP
  checks, and VFS boundaries
- own stable workspace snapshots, source databases, and package graphs
- memoize semantic and elaboration results in Salsa at declaration and owner grain
- assemble immutable analysis snapshots and concrete hardware inspection indexes that
  downstream tooling can query
- coordinate stage execution without redefining stage semantics

## Forbidden Responsibilities

- defining semantic facts or elaboration rules
- owning editor query DTOs or query ranking policy
- LSP protocol mapping, diagnostic publish scheduling, or debounce
- backend text emission
- performing network acquisition outside explicit caller-supplied transports

## Public Surface Policy

Public items are restricted to workspace and session handles, manifest and lock types,
hardware inspection types, and stable snapshot access shared by CLI, `syl_query`, LSP, and
embedders. The Salsa database, tracked IDs, and orchestration helpers stay private to this
crate. `syl_session` exposes state boundaries and sema-owned semantic analysis access
(`AnalysisSnapshot::hir_analysis()` and `AnalysisSnapshot::tir_analysis()`). Opaque summary
access stays read-only through `AnalysisSnapshot::opaque_summaries()` and
`Project::opaque_summaries()`, while workspace-level trusted overlays are registered through
`AnalysisHost::set_opaque_summaries()` or `AnalysisHost::register_opaque_summary()`. This
keeps the merged summary surface shared across session, query, LSP readers, and elaboration
consumers.

`AnalysisHost::from_manifest()` configures roots and loads trusted summaries.
`AnalysisHost::load_manifest_opaque_summaries()` also supports callers that merge their own
root overrides first. The private codec requires `schema_version = 1` and merges `.json` and
`.toml` files in declaration order through sema-owned summary builders. It preserves existing
host overlays and publishes a revision only when the merged table changes. Serialization
dependencies stay in this crate so downstream CLI and LSP callers can load manifests without
importing `syl_sema`.

`apply_manifest()` replaces configuration and summaries atomically after metadata loads, and
`reconfigure()` preserves summaries. Both preserve unsaved document overlays.
`clear_opaque_summaries()` resets registered metadata with an empty table treated as a no-op,
and `refresh_inputs()` updates disk roots without building a snapshot. `TextDocumentEdit` and
`apply_document_changes_at_version()` apply sequential UTF-16 edits atomically, committing
only when the full batch is valid, including full replacements, CRLF lines, and surrogate
pairs.

`AnalysisSnapshot::package_elaboration_diagnostics_with_token()` runs cancellable hardware
diagnostics for one package and its import closure independently of errors in unrelated
packages. Ordinary package stage diagnostics stay free of elaboration work.

### Manifests, locks, and passive IP

`ProjectManifest::discover()` and `ProjectManifest::discover_and_load()` search upward from a
file or directory for `syl.toml`. `discover_with_vfs()`, `load_with_vfs()`, and
`discover_and_load_with_vfs()` accept an explicit `Vfs`.
`ProjectManifest::load_tracking_inputs()` runs offline, reports resolved package directories
and declared IP files to a file-watcher callback after path resolution and before lock
verification, and returns only a verified manifest.

The optional `[project]` table holds `name`, `version`, `edition`, and `exports`, and
`[paths]` holds `workspace_roots`, `std_roots`, `package_roots`, and `opaque_summaries`.
Omitted `workspace_roots` defaults to the manifest directory, and an explicit empty array
stays empty. Paths resolve relative to that directory, canonicalize when present, and
normalize lexically otherwise. Root order is preserved and duplicates are removed. Include
`schema_version = 1` at the root when listing dependencies, naming any `ip.files`, or setting
`project.exports` (including an empty export list). Unknown fields, unsupported schema
versions, blank project names and blank configured paths raise `ProjectError`.

A dependency must declare the expected package name and an exact semantic version. It must
contain at least one Syl source or passive IP file. Only the root project may configure
`std_roots`, `package_roots` or trusted `opaque_summaries`. Its `project.exports` lists module
paths. Omitting the list exports all modules. An empty list exports none. Unknown or repeated
module paths fail dependency resolution. A package may import its own modules, the standard
library and exports of direct dependencies.

The root manifest owns `syl.lock` (`DependencyLock`, `LockedPackage`), which stores
deterministically ordered package metadata, `semver` versions, and SHA-256 checksums across
locked manifests, Syl sources, and passive third-party IP files (`ip.files`, read through
`ProjectManifest::ip_files()`). Dependency manifests contribute source packages, direct edges,
and explicitly listed IP files. `ProjectConfig::with_search_roots()` replaces search roots
while preserving the locked package catalog. Use `ProjectManifest::dependency_inputs()` for
the resolved dependency manifests, source and IP files and, when managed, the lockfile. Watch
`manifest_path()` separately.

Ordinary loading (`load()`, `load_with_vfs()`, and `load_tracking_inputs()`) runs offline and
never writes `syl.lock` or fetches remote sources. `ProjectManifest::update_lockfile()`
resolves the local dependency graph and atomically writes `syl.lock`, failing with
`ProjectError::DependencyLock` if `syl.toml` changes during the update. Remote Git acquisition
runs only through an explicit caller-supplied transport passed to
`ProjectManifest::update_lockfile_with()` or `ProjectManifest::fetch_dependencies()` using
`GitDependency`. In `fetch_dependencies()`, URLs or revisions outside the existing lock never
reach the transport, and the populated tree is verified against the lock.

### Hardware inspection

`hardware::HardwareIndex` specializes one top module over a single immutable
`AnalysisSnapshot` and excludes snapshot-local allocation IDs from its public results.
`HardwareIndex::build()` uses declared top parameter defaults, `HardwareIndex::for_uri()`
inspects only the import closure of a document and selects a unique root declared in that
document when `top` is omitted, and `HardwareIndex::with_parameters()` applies explicit
top-level `Bindings` while rejecting missing required parameter values.

`HardwareIndex::signals_at()` takes a document URI and a zero-based UTF-16 `SourcePosition`.
It returns a sorted, deduplicated `Vec<&str>` of concrete signal paths at the most specific
matching source span. A shared declaration may match multiple specializations.

`HardwareIndex::inspect()` returns a serializable `hardware::Inspection` value. The versioned
schema (`SCHEMA_VERSION`) includes hierarchy, signal metadata, `Latency`, and `Crossing` CDC
edges. Source locations record half-open spans with zero-based UTF-16 positions and byte
offsets. Instance parameters serialize natural numbers as decimal strings and booleans as JSON
booleans.

With no signal selected, the result lists all signals and skips path enumeration. Set
`InspectOptions::signal` to a case-sensitive full or top-relative signal path to return only
that signal and bounded `CombinationalPath` traces in both directions. The hierarchy and CDC
edges still cover the entire specialization. Clock and reset edges remain distinct from data
drivers. The default `max_depth` is 32 edges per path (range 1–256), and `max_paths` is 64
across both directions (range 1–1024). Check `truncated` before treating the paths as
exhaustive.

`HardwareIndex::inspect_focused()` requires a selected signal and returns a
`FocusedInspection` with its instance chain and incident clock crossings. Compare
`hierarchy_total` and `cdc_edges_total` with their list lengths to see how much
design context was omitted. The `truncated` flag still refers only to paths.

For a bounded result, pass a `PageRequest` to `inspect_focused_page()` or
`inspect_document_page()`. A document query can return candidate IDs or a
focused signal. The dependency page covers drivers first, then consumers.
Repeat the identical query with `PageInfo::next` until it is absent. Discard
accumulated results on `HardwareError::StaleCursor`. A malformed token returns
`InvalidCursor`. Page size ranges from 1 to `MAX_PAGE_SIZE`.

Handle `HardwareError::Cancelled` separately from `Unavailable`. Other outcomes include
`UnknownTop`, `AmbiguousTop` with sorted candidate names, `UnknownSignal`, `InvalidLimit`,
`InvalidDesign`, and `LimitExceeded`.

### Standard library lookup

Explicit `std_roots` take precedence over automatic discovery. With no explicit roots,
sessions consult `SYL_STD_ROOT`, then search upward from `workspace_roots` and the executable
for `share/syl/std` or `examples/std`. Standalone installations unpack the build-time source
snapshot into a private temporary directory kept until the session ends, and embedded disk
assets map to deterministic `syl-std:///<sha256>/<path>` URIs. Reloading a manifest reuses the
same directory and file URIs, including when switching back from an explicit standard root.
The package's `std` link tracks `examples/std` without duplicating sources. Set
`ProjectConfigBuilder::no_std(true)` or `ProjectConfig::with_no_std(true)` to disable
automatic discovery for isolated sessions while still applying explicit `std_roots`.
