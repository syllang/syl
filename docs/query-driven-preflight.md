# Salsa Query Preflight Record

This document records the Salsa dependency pins, Minimum Supported Rust Version (MSRV) verification, concurrency model, and session cutover invariants established on `epic/query-driven`.

## Dependency Pins and Rust Toolchain Floor

`Cargo.toml` and `Cargo.lock` pin the Salsa query engine at an exact patch revision to preserve macro compatibility across proc-macro and declarative-macro crates:

- **`salsa = "=0.28.2"`**
- **`salsa-macro-rules = "=0.28.2"`** — pinned explicitly because `salsa-macros 0.28.2` is source-incompatible with `salsa-macro-rules 0.28.3+`
- **`salsa-macros 0.28.2`** — locked transitive dependency of `salsa 0.28.2`

The workspace declares **`workspace.package.rust-version = "1.88"`** (documented in `CONTRIBUTING.md`), while `rust-toolchain.toml` tracks the `stable` channel (`>= 1.88`).

### Toolchain Floor Verification

Checking the workspace against `rustc 1.88.0 (6b00bc388 2025-06-23)` passes cleanly (`exit 0`):

```sh
cargo +1.88.0 check --workspace --all-targets
```

Earlier toolchains such as `rustc 1.85.0 (4d91de4e4 2025-02-17)` fail during Cargo version resolution (`exit 101`) because lockfile ICU dependencies require `rustc 1.86` and every workspace crate enforces `rust-version = "1.88"`:

```text
error: rustc 1.85.0 is not supported by the following packages:
  icu_collections@2.2.0 requires rustc 1.86
  ...
  syl_session@0.1.0 requires rustc 1.88
```

## Snapshot Concurrency Model and Verified Invariants

`AnalysisSnapshot` implements `Send + Sync` so language-server and CLI worker threads can evaluate queries concurrently. Because a Salsa database handle holds thread-local state that is `Send` without being `Sync`, `AnalysisHost` stores the active database generation behind a `Mutex` paired with an in-flight read/write lock. Concurrent queries clone a database handle out of the `Mutex` while holding a read guard, and input publication acquires the write guard before mutating state.

The `syl_session` cutover test suite exercises the production snapshot and query pipeline across seven concurrency and isolation properties:

- **Snapshot isolation** (`older_snapshot_answers_from_its_own_inputs` in `crates/syl_session/src/cutover_tests.rs`): an existing snapshot continues returning results derived from its captured revision after newer edits are published to the host.
- **Workspace input refresh** (`disk_import_root_config_std_and_documents_refresh_inputs` in `crates/syl_session/src/cutover_tests.rs`): changes to on-disk imports, project roots, configuration, standard-library roots, and in-memory document overlays invalidate and refresh their corresponding Salsa inputs.
- **Same-key cooperative cancellation** (`cancelled_owner_does_not_store_while_same_key_waiter_finishes` in `crates/syl_session/src/cutover_tests/cancel_tests.rs`): cancelling one in-flight `workspace_elaboration` request never commits a partial memo; a concurrent request waiting on the same key completes normally, and subsequent retries reuse the completed memo.
- **Independent request cancellation** (`cancelling_one_request_does_not_stop_another` in `crates/syl_session/src/cutover_tests.rs`): cancelling a token for one request leaves unrelated concurrent requests uninterrupted.
- **Overlapping revision span isolation** (`overlapping_revisions_read_their_own_text_and_spans` and `overlapping_revisions_keep_their_diagnostic_spans` in `crates/syl_session/src/cutover_tests/concurrency_tests.rs`): two revisions arm independent synchronization gates inside `workspace_elaboration` and release only once both revisions are simultaneously in flight. On the elaborating fixture, each revision's assignment literal AST span carries its own `SourceId` and slices to `"1"` or `"0"`; on the unresolved-name fixture, both the AST identifier span and the semantic diagnostic span carry that revision's `SourceId` and slice to `"old_name"` or `"new_name"`.
- **Snapshot drop safety** (`dropping_the_old_snapshot_does_not_cancel_the_new_revision` and `dropping_the_new_snapshot_does_not_cancel_the_old_revision` in `crates/syl_session/src/cutover_tests/concurrency_tests.rs`): dropping either the older or newer `AnalysisSnapshot` while the other revision is paused inside `workspace_elaboration` allows the surviving revision to finish and return its hardware design.
- **Language recursion vs. Salsa dependency cycle** (`language_recursion_returns_deterministic_diagnostics` and `salsa_query_cycle_is_not_a_language_diagnostic` in `crates/syl_session/src/cutover_tests/cycle_tests.rs`): user-level recursion produces deterministic `E_MIDDLE_*` diagnostics, whereas a self-recursive Salsa probe query panics immediately with `dependency graph cycle`.
