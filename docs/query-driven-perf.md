# Query-Driven Performance and Memory Benchmarks

`syl_session` and `sylc` execute parsing, name/type resolution, per-module lowering, and whole-design hardware elaboration on a Salsa incremental query database. This document records the query architecture, latency and memory budgets, per-stage execution counts, and 50/100-file workspace scaling measurements for the query-driven compiler.

The benchmark harnesses live in `#[ignore]` integration and unit tests so routine `scripts/quality_gate.sh` checks stay fast across developer machines while allowing deterministic `--release` profiling on demand.

## Test Environment and Methodology

The MVP and two-cell incremental benchmarks (2026-10-07 and 2026-10-11) ran under the following configuration:

- **Host**: AMD Ryzen 9 7950X (32 hardware threads), Linux 7.0.13-arch1-1
- **Toolchain**: `rustc 1.96.0 (ac68faa20 2026-05-25)`, `release` profile
- **Sample counts**: `n = 7` iterations for cold loads and incremental edits; `n = 21` iterations for repeated IDE memo lookups
- **Percentiles**: nearest-rank index `round((n - 1) * fraction)` over sorted samples (with `n = 7`, p95 equals the maximum observed sample; `0` or `1` µs IDE timings reflect memo hits below timer resolution)
- **Workloads**:
  - **MVP workspace**: `examples/mvp` with standard library root `examples/std`
  - **Two-cell edit fixture**: `lib.syl` (`Alpha`) imported by `app.syl` (`Beta`)

Run both harnesses from a clean release build:

```sh
cargo test -p syl_session --release --lib query_cutover_measurements -- --ignored --nocapture
cargo test -p sylc --release --test query_perf_test -- --ignored --nocapture
```

Each invocation emits one structured `SYL_PERF_SESSION` or `SYL_PERF_EMIT` JSON summary line.

## MVP Latency and Memory Budgets

The shipping query pipeline (per-module EIR split `e63394a` with constant-cycle detection and same-key cancellation isolation) enforces two workspace regression budgets on `examples/mvp`:

- **End-to-end cold MVP latency** (load, semantic diagnostics, HWIR lowering, and SystemVerilog emission): **p50 ≤ 31,000 µs**, **p95 ≤ 42,000 µs**
- **Multi-snapshot memory footprint** (four concurrent live `examples/mvp` `AnalysisSnapshot` instances): **`VmRSS` ≤ 40,000 KB**, **`VmHWM` ≤ 40,000 KB**

| Workload | Samples (`n`) | p50 (µs) | p95 (µs) |
| --- | ---: | ---: | ---: |
| Cold two-cell pair: diagnostics + HWIR | 7 | 324 | 1,162 |
| Repeated IDE queries on one file | 21 | 1 | 1 |
| Body edit (`y := 1` → `y := 0`), then HWIR | 7 | 156 | 241 |
| Signature edit (`return 1` → `return 2`), then HWIR | 7 | 170 | 180 |
| Cold `examples/mvp`: diagnostics + HWIR | 7 | 8,803 | 13,225 |
| Cold `examples/mvp`: SystemVerilog emit | 7 | 8,109 | 13,695 |

Holding four live `examples/mvp` snapshots simultaneously consumes **`VmRSS` 32,724 KB** and **`VmHWM` 32,724 KB**. On the two-cell fixture, both the body edit and the signature edit recompute `owner_module_eir` once and `workspace_elaboration` once (`body_edit_modules=1`, `body_edit_designs=1`, `signature_edit_modules=1`, `signature_edit_designs=1`).

## Per-Module Lowering Granularity (`f918f2c` vs. `e63394a`)

Commit `f918f2c` executed Const MIR, Map IR, EIR lowering, driver analysis, and DRC inside a single monolithic `workspace_elaboration` query. Commit `e63394a` splits Const MIR, Map IR, and per-module EIR lowering (`owner_module_eir`) into dedicated module-scoped Salsa queries while keeping cross-module driver facts, DRC, and HWIR assembly in `workspace_elaboration`.

| Metric | Monolithic (`f918f2c`) p50 / p95 | Module split (`e63394a`) p50 / p95 |
| --- | ---: | ---: |
| Cold pair (µs) | 274 / 970 | 351 / 1,066 |
| Repeated IDE (µs) | 0 / 1 | 0 / 1 |
| Body edit (µs) | 137 / 167 | 147 / 171 |
| Signature edit (µs) | 133 / 398 | 155 / 161 |
| Cold MVP HWIR (µs) | 8,336 / 12,569 | 7,917 / 12,139 |
| Cold MVP emit (µs) | 8,522 / 13,717 | 8,982 / 13,483 |
| Four live snapshots RSS / HWM (KB) | 30,188 | 32,740 |

With module-level queries, editing a single module executes `owner_module_eir` once (`1`) for the modified module and reuses memoized Const MIR, Map IR, and EIR results for every untouched module before running `workspace_elaboration` (`1`), whereas the monolithic pipeline re-lowered all modules inside `workspace_elaboration` (`owner_module_eir = 0`, `workspace_elaboration = 1`). Retaining per-module memos adds ~2.5 MB across four live MVP snapshots (`32,740` KB vs. `30,188` KB, comfortably below the `40,000` KB ceiling) and establishes the per-module invalidation boundary exercised by larger multi-file workspaces.

## Per-Stage Demand and `syl_query` IDE Facade (2026-10-11)

An expanded harness run on the same machine and `release` profile breaks down first-demand stage execution on a fresh `snapshot()` of the two-cell fixture (`parsed_file`, `owner_hir`, `owner_tir`, and `workspace_elaboration`) and adds `repeat_query_us`—21 consecutive calls through `syl_query`'s token-aware IDE entry points (`hover_at_with_token`, `definition_at_with_token`, `completions_at_with_token`, and `document_diagnostics_with_token`) alongside `repeat_ide_us` on the `syl_session` facade:

```text
SYL_PERF_SESSION {"profile":"release","cold_pair_us":{"n":7,"p50":308,"p95":1208},"repeat_ide_us":{"n":21,"p50":1,"p95":6},"body_edit_us":{"n":7,"p50":144,"p95":156},"signature_edit_us":{"n":7,"p50":153,"p95":162},"cold_mvp_hwir_us":{"n":7,"p50":8493,"p95":12664},"body_edit_modules":1,"body_edit_designs":1,"signature_edit_modules":1,"signature_edit_designs":1,"four_snapshot_rss_kb":32772,"four_snapshot_hwm_kb":32772,"stages":{"n":7,"parse_us":{"n":7,"p50":0,"p95":0},"hir_us":{"n":7,"p50":37,"p95":37},"tir_us":{"n":7,"p50":9,"p95":9},"elab_us":{"n":7,"p50":119,"p95":122},"parse_count":2,"hir_count":3,"tir_count":3,"elab_count":1}}
SYL_PERF_EMIT {"profile":"release","cold_mvp_emit_us":{"n":7,"p50":8116,"p95":14344},"repeat_query_us":{"n":21,"p50":2,"p95":3}}
```

Stage execution counts come from the final iteration of the seven-sample run, confirming memo hits (`2`–`3` µs across four IDE queries) and MVP cold timings well within budget.

## Shared Parsing and 50/100-File Workspaces (2026-11-21)

Measured against commit `69ace8b` (Wave 1 shared parsing) on the AMD Ryzen 9 7950X (32 hardware threads, Linux 7.2.6-arch2-1, `rustc 1.96.0`, `release` profile, 7 sequential samples per scenario).

### Shared Parse Memo Architecture

`ProjectResolver` stages each discovered source file into Salsa before following its `use` imports. The `parsed_file` query owns syntax parsing and returns a shared `Arc` bundling the AST, node index, and parse diagnostics:

- Unchanged files reuse their existing `parsed_file` memo across revisions without re-lexing or re-parsing, and cloned snapshots share the underlying `Arc` allocations directly.
- Snapshot publication invalidates older generations before mutating the first Salsa input, so cooperative cancellation between files or mid-parse leaves existing snapshots isolated and allows subsequent publications to retry cleanly.

### Four-Layer Synthetic Workspace DAG

The `scale_fixture_tests.rs` generator constructs four-layer module DAGs at 50-file and 100-file scales:

- **5 / 10 definition files**: each declares two constants, an `enum`, a `bundle`, a width function, and a `map`.
- **20 / 40 leaf files**: each defines a combinational cell referencing an imported constant, bundle, and map alongside a clocked register cell.
- **20 / 40 subsystem files**: each combines `place` and `inplace` instantiations across two leaf modules.
- **5 / 10 top root files**: each instantiates four subsystems. Only top files are passed as roots, requiring import discovery to traverse the full DAG.

All declarations carry unique names, elaborating to **65 HWIR modules** (`15,023` emitted SystemVerilog bytes) at 50 files and **130 HWIR modules** (`30,048` emitted bytes) at 100 files. Disk fixture generation and file writes happen outside the timed window:

- **Cold load**: measures `AnalysisHost` construction, snapshot discovery, semantic diagnostics, HWIR elaboration, and (in the CLI harness) `SystemVerilogBackend::emit`.
- **Incremental edits**: start from a warmed host and time snapshot publication plus the target queries:
  - *Leaf body edit (`IDE` / `HWIR`)*: flips `eq 0` to `eq 1` in `leaf_0.syl` without shifting byte spans; the IDE workload queries HIR, TIR, and grouped diagnostics for `leaf_0.syl` without triggering elaboration.
  - *Constant signature edit (`HWIR`)*: changes `W_0` from `8` to `9` in a definition module, invalidating 20 dependent HIR/TIR modules and 4 combinational leaf EIR modules.

Reproduce all scale and MVP benchmarks:

```sh
cargo test -p syl_session --release --lib scale_workspace_measurements -- --ignored --nocapture
cargo test -p sylc --release --test query_perf_test scale_emit_measurements -- --ignored --nocapture
cargo test -p syl_session --release --lib query_cutover_measurements -- --ignored --nocapture
cargo test -p sylc --release --test query_perf_test cold_mvp_emit_measurements -- --ignored --nocapture
```

### Scale Latency and Query Invalidation Counts

| Scenario | 50 files p50 / p95 (µs) | 100 files p50 / p95 (µs) |
| --- | ---: | ---: |
| Cold load through HWIR | 54,374 / 75,355 | 131,332 / 140,093 |
| Leaf body edit → IDE queries | 1,629 / 1,691 | 3,039 / 3,210 |
| Leaf body edit → HWIR | 14,585 / 18,783 | 38,701 / 44,046 |
| Constant signature edit → HWIR | 23,154 / 26,931 | 50,812 / 53,156 |
| Cold load through SystemVerilog emit | 61,788 / 89,613 | 142,965 / 167,579 |

Cold loads parse each file exactly once (`cold_parse_count` = `50` and `100`). Incremental query execution deltas are identical across both workspace sizes and all seven iterations:

| Edit workload | `parsed_file` | `owner_hir` | `owner_tir` | `owner_module_eir` | `workspace_elaboration` |
| --- | ---: | ---: | ---: | ---: | ---: |
| Leaf body edit (IDE) | 1 | 1 | 1 | 0 | 0 |
| Leaf body edit (HWIR) | 1 | 1 | 1 | 1 | 1 |
| Constant signature edit (HWIR) | 1 | 20 | 20 | 4 | 1 |

Process-wide `/proc/self/status` readings after dropping the scale snapshots record `59,488 / 59,488` KB (`VmRSS / VmHWM`) after the 50-file suite and `101,592 / 101,592` KB cumulatively after the 100-file suite in the same test process (reflecting allocator retention across sequential runs). Concurrent MVP metrics on the same build remain well within the 40,000 KB / 31 ms p50 budgets: cold HWIR `7,966 / 12,984` µs, cold emit `8,619 / 14,796` µs, four live snapshots `33,308 / 33,308` KB, and two-file stage parsing `snapshot_parse_count = 2` with `post_snapshot_parse_count = 0`.

### Structural Invariants Locked in Continuous Testing

Always-on (non-ignored) unit tests enforce the structural query counts behind these timings on every CI run:

- **10-file sharing test**: exercises both `AnalysisHost` and `ProjectResolver`, asserting `N` parses on cold load + HWIR, `0` parses on an unchanged snapshot, `1` parse on a single leaf edit, and pointer equality across shared `Arc` AST and node-index allocations while older snapshot text and spans remain immutable.
- **Mid-staging cancellation test**: triggers cancellation after staging one modified file—both between files and inside a second changed file's `parsed_file` query—verifying that the prior snapshot still elaborates its original design and a subsequent uncancelled publication succeeds.
- **Scale delta assertions**: every scale run asserts `cold_parse_count == file_count`, `parse_delta == 1` on single-file edits, zero elaboration queries during IDE-only demand, and exactly one `workspace_elaboration` per HWIR edit.

### Raw Harness Output

```text
SYL_PERF_SCALE {"profile":"release","file_count":50,"cold_load_hwir_us":{"n":7,"p50":54374,"p95":75355},"cold_parse_count":50,"leaf_body_edit_ide_us":{"n":7,"p50":1629,"p95":1691},"leaf_body_edit_ide_counts":{"parse_delta":1,"owner_hir_delta":1,"owner_tir_delta":1,"owner_module_eir_delta":0,"workspace_elab_delta":0},"leaf_body_edit_hwir_us":{"n":7,"p50":14585,"p95":18783},"leaf_body_edit_hwir_counts":{"parse_delta":1,"owner_hir_delta":1,"owner_tir_delta":1,"owner_module_eir_delta":1,"workspace_elab_delta":1},"sig_edit_hwir_us":{"n":7,"p50":23154,"p95":26931},"sig_edit_hwir_counts":{"parse_delta":1,"owner_hir_delta":20,"owner_tir_delta":20,"owner_module_eir_delta":4,"workspace_elab_delta":1},"rss_kb":59488,"hwm_kb":59488}
SYL_PERF_SCALE {"profile":"release","file_count":100,"cold_load_hwir_us":{"n":7,"p50":131332,"p95":140093},"cold_parse_count":100,"leaf_body_edit_ide_us":{"n":7,"p50":3039,"p95":3210},"leaf_body_edit_ide_counts":{"parse_delta":1,"owner_hir_delta":1,"owner_tir_delta":1,"owner_module_eir_delta":0,"workspace_elab_delta":0},"leaf_body_edit_hwir_us":{"n":7,"p50":38701,"p95":44046},"leaf_body_edit_hwir_counts":{"parse_delta":1,"owner_hir_delta":1,"owner_tir_delta":1,"owner_module_eir_delta":1,"workspace_elab_delta":1},"sig_edit_hwir_us":{"n":7,"p50":50812,"p95":53156},"sig_edit_hwir_counts":{"parse_delta":1,"owner_hir_delta":20,"owner_tir_delta":20,"owner_module_eir_delta":4,"workspace_elab_delta":1},"rss_kb":101592,"hwm_kb":101592}
SYL_PERF_SCALE_EMIT {"profile":"release","file_count":50,"cold_load_emit_us":{"n":7,"p50":61788,"p95":89613},"emitted_bytes":15023}
SYL_PERF_SCALE_EMIT {"profile":"release","file_count":100,"cold_load_emit_us":{"n":7,"p50":142965,"p95":167579},"emitted_bytes":30048}
SYL_PERF_SESSION {"profile":"release","cold_pair_us":{"n":7,"p50":321,"p95":1270},"repeat_ide_us":{"n":21,"p50":0,"p95":1},"body_edit_us":{"n":7,"p50":140,"p95":174},"signature_edit_us":{"n":7,"p50":156,"p95":159},"cold_mvp_hwir_us":{"n":7,"p50":7966,"p95":12984},"body_edit_modules":1,"body_edit_designs":1,"signature_edit_modules":1,"signature_edit_designs":1,"four_snapshot_rss_kb":33308,"four_snapshot_hwm_kb":33308,"stages":{"n":7,"parse_us":{"n":7,"p50":0,"p95":0},"hir_us":{"n":7,"p50":65,"p95":68},"tir_us":{"n":7,"p50":24,"p95":28},"elab_us":{"n":7,"p50":101,"p95":106},"snapshot_parse_count":2,"post_snapshot_parse_count":0,"hir_count":4,"tir_count":4,"elab_count":1}}
SYL_PERF_EMIT {"profile":"release","cold_mvp_emit_us":{"n":7,"p50":8619,"p95":14796},"repeat_query_us":{"n":21,"p50":2,"p95":3}}
```
