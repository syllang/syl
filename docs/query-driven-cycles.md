# Query-Driven Cycle Rules

Syl separates **user-level language recursion** from **Salsa query-graph cycles**. Recursive or mutually referential Syl constructs—cyclic module imports, recursive data layouts, cyclic constant definitions, and self-referential maps—are resolved and diagnosed deterministically by semantic analysis passes. Production language queries never recurse into their own Salsa query key to model user code, and Salsa cycle recovery (`cycle_fn`) never arbitrates language semantics.

These rules are verified in `crates/syl_session/src/cutover_tests/cycle_tests.rs` by `language_recursion_returns_deterministic_diagnostics` and `salsa_query_cycle_is_not_a_language_diagnostic`. Every test evaluates the same `AnalysisSnapshot` twice to confirm identical diagnostics and deterministic `source:start..end` byte-offset spans.

## Stage Aggregation vs. Diagnostic Reporting

Compiler diagnostics originate across four stages—`parse`, `HIR`, `TIR`, and `elaboration`—and different session APIs aggregate them according to their consumer:

- **Production semantic diagnostics (`semantic_diagnostics`)**: `diagnostics_from` in `crates/syl_session/src/query/lower.rs` returns the first non-empty stage among `HIR`, `TIR`, and `elaboration` for each package shard, omitting parse errors rather than concatenating downstream cascades. In multi-shard workspaces, `semantic_diagnostics` merges the per-shard outputs and deduplicates entries in first-seen order.
- **IDE stage groups**: the grouped diagnostic API exposes `parse`, `HIR`, and `TIR` as separate stage buckets (with the elaboration bucket left empty) instead of flattening them into a single list.
- **Cutover cycle report (`report` in `cycle_tests.rs`)**: queries `parse`, `HIR`, `TIR`, and `semantic` independently and prints all four sections in order, preserving the exact emission order within each section. For example, on the missing-import fixture (`use b.missing` at `0:0..13` and `y := missing` at `0:42..49`), `HIR` emits `E_MIDDLE_UNKNOWN_IMPORT` followed by `E_MIDDLE_UNRESOLVED_NAME`, `TIR` emits `E_MIDDLE_UNRESOLVED_NAME`, and `semantic` retains the `HIR` pair once in first-seen order without duplicating the `TIR` error.

## Import and Name Graph

Syl has no visibility modifiers: every top-level declaration in a module is visible throughout that module and to any module that imports it with `use`. Cycles in the module import graph are permitted, while unresolved imports and value-level cycles are caught by their respective semantic passes:

| Scenario | Permitted | Outcome | Owning pass |
| --- | --- | --- | --- |
| Mutual `use` of existing declarations (`import cycle` fixture) | Yes | Zero diagnostics; zero HWIR modules when neither file defines a `cell` | `syl_sema` import resolution (surfaced by `syl_session`) |
| `use b.missing` (`0:0..13`) followed by `y := missing` (`0:42..49`) | No | `HIR` emits `E_MIDDLE_UNKNOWN_IMPORT` on the `use` span and `E_MIDDLE_UNRESOLVED_NAME` on the reference; `TIR` emits `E_MIDDLE_UNRESOLVED_NAME`; `semantic` reports the `HIR` pair once. No HWIR module | `syl_sema` name resolution |
| Mutually imported `const` definitions referenced in a port width | Import allowed; value cycle rejected | `TIR` and `semantic` emit `E_MIDDLE_CONST_CYCLE` on each cyclic `const` initializer. No HWIR module | `syl_sema` declaration checking |

## Type and Generic Layout Recursion

Every `struct` and `bundle` must have a finite value layout. Declaration checking traverses all fields (including fixed-size array elements) after substituting concrete generic arguments, recording `(DefId, generic_args)` along the expansion path up to a maximum polymorphic expansion depth of 64.

Direct recursion, mutual recursion, and generic-instantiated recursion (such as `struct Rec { child: Box<Rec> }`) emit `E_MIDDLE_RECURSIVE_STRUCT` on the recursive field, while cyclic hardware bundles emit `E_MIDDLE_RECURSIVE_BUNDLE`. Both errors appear in `TIR` and `semantic` diagnostics and halt HWIR lowering even when no cell instantiates the type. Finite nested instantiations such as `Box<Box<nat>>`—as well as types carrying unused generic parameters—have finite layouts and elaborate cleanly.

## Constant and Enum Recursion

Constant evaluation and width lowering distinguish between immediate value demand (where a concrete `nat` or Const MIR value must be computed) and symbolic width expressions:

| Scenario | Demanded value | Outcome | Owning pass |
| --- | --- | --- | --- |
| `const A = B` and `const B = A` used in `UInt<A>` | Declaration or port width | `TIR` and `semantic` emit `E_MIDDLE_CONST_CYCLE` on the cyclic initializers. No HWIR module | `syl_sema` declaration DFS, backed by EIR width validation |
| Cross-module `const` cycle split across two files | Declaration or port width | Identical `E_MIDDLE_CONST_CYCLE` diagnostics with spans in each file; the mutual import itself adds no error | `syl_sema` declaration DFS across resolved `DefId`s |
| Mutually referential `enum` discriminants | `nat` discriminant | `TIR` and `semantic` emit `E_MIDDLE_REQUIRES_NAT` on the discriminant expression (`State.Idle` at `0:24..28`). No HWIR module | `syl_sema` enum checking |
| Long-running `const` function exceeding evaluation budget | Const MIR value | Emits `E_MIDDLE_CONST_STEP_LIMIT` at `10_000` evaluation steps and leaves the constant unvalued | `crates/syl_sema/src/ir/const_mir/eval.rs` (`const_evaluator_reports_structured_step_limit_for_long_running_const_fn`) |

During `TIR` constant evaluation, the evaluator carries a visited definition set and resolves each referenced `const` in its declaring owner, allowing cyclic constants inside `if` conditions, loop bounds, or struct fields to recover cleanly without overflowing the Rust call stack. EIR independently validates port, signal, and storage width expressions before hardware lowering, reporting `E_MIDDLE_CONST_CYCLE` at the width's origin if a cycle reaches elaboration.

When a width expression calls a function without forcing Const MIR evaluation—such as `const WIDTH = burn(20000)` used in `UInt<WIDTH>`—width lowering preserves the symbolic call (`call(burn,20000)`), emits no diagnostic, and produces one HWIR module. The `10_000`-step evaluator budget applies only when concrete constant evaluation is demanded.

## Map Inlining and Function Recursion

Calls to a `map` inline the map body during hardware elaboration. If inlining reaches a map definition that is already active on the inlining stack, EIR lowers the expression to `unsupported("map cycle")`; validation then emits `E_MIDDLE_UNSUPPORTED_HW_VALUE_EXPR` (`expression is not supported by hardware value lowering`) on the assignment (`y := ping(x)` at `0:110..122`) and suppresses HWIR generation. By contrast, a non-recursive identity map called as `y := ping(x)` inlines cleanly into one HWIR module with zero diagnostics.

Function calls inside width expressions stay symbolic along the width-lowering path: `const STEPS = depth(1)` (where `depth` calls `depth(0)`) lowers to `call(depth,1)` and produces one HWIR module without triggering either a query cycle or a step-limit error.

Const-phase checking validates function bodies for local types, mutability, call targets, branch conditions, and return paths. Map return expressions and `match` / `select` arms must match their declared types, while bare integer literals, `zero()`, and `z()` preserve contextual hardware typing. Zero-width signature stubs bypass body validation so incremental cross-module signature queries never synthesize spurious missing-return diagnostics.

## Duplicate Module Files

Distinct file URIs in a workspace must not resolve to the same logical module path. When a collision occurs, session HIR assembly emits `E_DUPLICATE_MODULE_FILE` on each subsequent URI in lexical order, attaching related location info that points to the lexically first URI. Error recovery selects that first URI deterministically regardless of root discovery order, surfaces the diagnostic in both CLI `semantic_diagnostics` and IDE `HIR` stage groups (including for empty files), and halts HWIR emission.

## Salsa Query Cycle Probe

To verify that unintended compiler-internal query recursion fails fast rather than masquerading as a language diagnostic, the test-only `query_cycle_probe` query reads the active revision's files and invokes itself without a `cycle_fn`. Salsa aborts the self-call with a `dependency graph cycle` panic—confirming that true dependency-graph cycles never produce `E_MIDDLE_*` diagnostics or persist in the session memo table.
