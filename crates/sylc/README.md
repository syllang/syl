# sylc

## Responsibilities

`sylc` is the command-line boundary for the compiler toolchain.

## Inputs

- CLI arguments and filesystem paths
- versioned TOML register maps for `syl_csr`
- workspace roots resolved from the current process environment
- `syl.toml` project manifests, `syl.lock` lockfiles, and optional trusted opaque summary
  files
- diagnostics and HW IR obtained through `syl_session` and `syl_emit`
- standalone `.v` or `.sv` sources for `import-sv`, VCD recordings for `trace`, JSON test
  plans for `test`, and saved hardware reports for `report`

## Outputs

- process exit status (`0` on success, `1` on compiler or runtime failure, `2` on Clap usage
  error)
- generated Syl `SimpleBus` peripherals, C headers, Rust constants, and Markdown register
  references
- human-readable or schema v1 JSON diagnostics on stderr
- command-specific data on stdout or user-selected output paths, including emitted
  SystemVerilog, RTL bundles, source maps, VCD waveforms, hardware reports, and JSON summaries

## Allowed Dependencies

- normal workspace dependencies `syl_csr`, `syl_emit`, `syl_session`, `syl_sim`, `syl_span`,
  `syl_sv_names`, and `syl_syntax`
- CLI parsing and serialization crates `clap`, `serde`, `serde_json`, `toml`, `roxmltree`,
  `sha2`, `tempfile`, and `url`
- platform-specific dependencies `rustix` on Unix and `winapi-util` on Windows
- test-only white-box workspace dependencies `syl_elab`, `syl_hw`, `syl_query`, and `syl_sema`

## Forbidden Dependencies

- normal dependencies on `syl_elab`
- normal dependencies on `syl_hir`
- normal dependencies on `syl_sema`
- normal dependencies on `syl_hw`
- normal dependencies on `syl_query`
- `syl_lsp`
- `tower-lsp`

## Allowed Responsibilities

- parse CLI flags and decide input/output paths
- invoke session loading, diagnostics, and emission in order
- format user-facing command-line diagnostics

## Forbidden Responsibilities

- owning compiler-stage logic
- acting as a library facade
- embedding LSP or editor protocol behavior
- adding runtime dependencies on compiler internals for convenience

## Public Surface Policy

This crate is a binary, so it should not grow a reusable library API unless the CLI contract
itself needs to be embedded. Any new public surface must be justified as part of the
command-line boundary.

## Usage

The first commands assume a project with a `syl.toml` manifest and `src/top.syl`. The last
command also supplies an explicit standard library directory. Commands using `examples/` run
from the repository root. Put the built `sylc` on `PATH` or substitute `target/debug/sylc`.

```sh
sylc check src/top.syl
sylc emit --manifest syl.toml --out design.sv
sylc --diagnostics-format json check
sylc --out design.sv --std-root ../stdlib src/top.syl
```

Direct invocation without a subcommand retains the legacy `emit` behavior. `check` runs
parsing, import resolution, semantic checks, and elaboration DRC. It never emits SystemVerilog
and rejects output options. A successful zero-input `check` such as
`sylc --diagnostics-format json check` requires a discovered or explicit `syl.toml` with
configured workspace roots. Outside a project with configured roots, pass an explicit file or
directory such as `sylc check examples/std/cdc.syl`.

`emit` checks first and writes SystemVerilog to stdout, `--out`, or `--out-dir` (one file per
module and a dependency-ordered filelist). Optional `emit` flags include `--top`, `--filelist`
(requiring `--out-dir`), `--source-map`, and `--source-comments`. Use a dotted Syl path for
ambiguous top names. A bare `--top` includes reachable definitions and keeps generics
parameterized. Add `--param K=V` for concrete RTL or supply a saved concrete instance.
Link external implementations separately. A bundle defaults to `filelist.f` under its output
directory. Error diagnostics and project or output errors exit with status 1. Warnings alone
do not fail checking.

The shared `--manifest`, `--no-std`, repeatable `--std-root` and `--package-root`, and
`--diagnostics-format human|json` flags work before or after any subcommand. Root flags retain
their declaration order even when repeated on both sides of the subcommand. CLI roots precede
manifest roots of the same kind, and duplicate roots are removed while preserving the first
occurrence.

### Additional commands

- `sylc instance design.syl --top Top --param N=4 --out top.json` records a concrete top
  with its effective parameters, port widths and input digests. Use `--template` without
  parameter overrides to record a template. Pass the project sources again when using
  `--instance top.json`. The saved selection does not bundle source files.
  Check `sylc capabilities --json` for commands that support saved instances or
  `--resource DECLARED=PATH` overrides. Override paths resolve from the working directory.
- `sylc fix --json` can preview a redundant output drive removal. With the same inputs,
  pass `--verify candidate.json --plan plan.json` to check the proposed change in memory
  and replay the selected plan. Review the result before editing your source files.

- `sylc inspect [FILE_OR_DIR ...]` reports hierarchy, drivers, consumers, structural latency
  and clock crossings. Set `--top NAME` when several roots exist. Select one full or
  top-relative path with `--signal ID`. Use `--json` for the [inspection
  schema](../../api/inspect-v1.schema.json). Add `--focus` with `--signal ID` to keep only
  the selected instance and its ancestors, plus crossings involving that signal.
  `--focus --json` uses the [focused schema](../../api/inspect-v2.schema.json).
  Add `--page-size N` (1–256) to page direct drivers followed by consumers.
  Repeat with the same options and `--cursor TOKEN` from `page.next` until
  it is null. A changed design or selection invalidates the cursor. Path
  enumeration has its own `--max-depth` and `--max-paths` limits.
- `sylc trace --vcd FILE` inspects four-state signals. When passing Syl sources, select the design
  with `--top NAME`, `--instance FILE` or `--case FILE`. Repeat `--signal PATH` to select signals and add `--changes` to list
  transitions. `--compare OTHER.vcd` compares settled timestamps by default. Use `--by-tick`
  for raw ticks or `--clock PATH` for edge alignment. A difference or unmatched tail exits 1.
- `sylc build --top NAME [FILE_OR_DIR ...]` writes RTL, `filelist.f`, `interface.md` and
  `report.json` under `--out-dir` (default `build`). `sylc synth --top NAME [FILE_OR_DIR ...]`
  also runs Yosys and reports mapped primitives. `sylc report [PATH]` reads a saved report
  without loading a project.
- `sylc prove --top NAME [FILE_OR_DIR ...]` uses k-induction on assertions. With `--bmc`
  it checks only the bounded prefix. `sylc cover --top NAME` selects one goal via
  `--goal OUTPUT` for a single-bit high value after reset, `--cover-stream SOURCE` for a
  stall followed by a transfer on the next edge, or a named cover property. Both commands
  accept [`--properties FILE`](../../docs/verification-protocol.md#check-a-property-without-editing-the-circuit)
  for predicates supplied by the test author. They use SymbiYosys with Yices by default or
  `--solver z3`. `sylc replay --top NAME --witness PATH` reproduces an expected first
  assertion failure in the native simulator.
- `sylc import-sv --top MODULE --out-dir DIR SOURCE...` uses Verilator to bind a SystemVerilog
  module to an `extern` cell. Supply standalone `.v` or `.sv` files in compilation order.
- `sylc deps [check|fetch|update]` checks or updates package dependencies without compiling or
  executing IP. `check` (the default) verifies the dependency graph without changing files,
  `fetch` populates missing Git snapshots for revisions already in `syl.lock`, and `update`
  acquires new Git pins, accepts reviewed local changes, and writes `syl.lock`. Pass
  `--offline` to avoid starting Git and `--json` to print the schema v1 graph and SHA-256 pins
  on stdout. Set `GIT_SSL_CAINFO` to a trusted CA bundle path for a private HTTPS CA.
- `sylc csr --check MAP.toml` validates a versioned TOML register map. Use
  `sylc csr --out-dir DIR MAP.toml` to generate a `SimpleBus` cell, C header, Rust constants
  and a Markdown register reference. Add `--wiring` to generate typed connections.
- `sylc capabilities` prints CLI help text without loading a project, and
  `sylc capabilities --json` writes a schema v1 command, argument, and output inventory to
  stdout. `sylc explain CODE` prints an offline explanation and checked example correction for
  any code listed under `diagnostics.explainable_codes` in `sylc capabilities --json`, with
  `--json` for schema v1 stdout output and `E_EXPLAIN` for unsupported codes.

## Native simulation

For a feedback loop, run `sylc sim examples/formal/checked_skid.syl --top CheckedSkid --interactive`.
Read the `ready` event before sending requests. The [JSON Lines guide](../../docs/verification-protocol.md)
shows how to drive ports, step clocks, read internal signals and report failures without writing a VCD.
This mode owns stdin and stdout. It rejects `--machine` and explicit batch, model or waveform options.

```sh
sylc sim examples/std/cdc.syl --top Sync2FFAsyncLow --cycles 4
sylc sim examples/std/cdc.syl --top Sync2FFAsyncLow --stimulus steps.json --vcd trace.vcd
```

Save the following JSON array as `steps.json` for the second command. Each entry drives a
simultaneous group of inputs, settles asynchronous resets and combinational logic, pulses
every clock in `clocks` together, then checks `expect`. All three fields are optional. Use
flattened top port names, fitting unsigned integers, booleans or binary strings containing 0,
1, X and Z. Use each port at most once per map. Pulse clocks through `clocks`.

```json
[
  {"drive":{"dst_rst_n":0,"async_in":1},"expect":{"sync_out":0}},
  {"drive":{"dst_rst_n":1},"clocks":["dst_clk"],"expect":{"sync_out":0}},
  {"clocks":["dst_clk"],"expect":{"sync_out":1}}
]
```

Automatic runs initialize inputs to zero, assert top resets according to polarity on the first
cycle and pulse all top clocks together. `--cycles` includes the reset cycle and defaults to
one. A repeated `--param K=V` binds a natural number or boolean. A repeated
`--mem-init MEMORY=FILE` overlays `readmemh` data before simulation. `--strict-unique` fails
on overlapping true guards. `--fail-on-x` rejects X or Z on top outputs at the end of each
step and on assertion resets or enabled conditions at each sampling edge. An asserted reset
masks the check. The command prints the cycle count and final output bits.

### External and reference models

`--extern-model TOP.INSTANCE=FILE` binds a trusted executable or Python 3 script to an
external instance. Repeat the flag for every external instance. `--reference-model FILE`
compares all settled top outputs after each drive and each clock transition. Each model speaks
JSON Lines v1, with a default timeout of 5000 ms per request including shutdown. Set
`--model-timeout-ms` to override it. The selected programs run on the host. Use only models
you trust.

The [register example](../../examples/models/register.py) can serve both roles in separate
processes.

```sh
sylc sim examples/models/register.syl --top MixedSwap --stimulus examples/models/stimulus.json --extern-model MixedSwap.ip=examples/models/register.py --reference-model examples/models/register.py
```

### Deterministic batch simulation

```sh
sylc sim examples/benchmarks/wide_alu_array.syl --top WideAluArray --batch 256 --cycles 1000 --seed 42
sylc sim examples/benchmarks/fault_hunt_pipeline.syl --top FaultHuntPipeline --backend cpu-simd --threads 4 --batch 7 --cycles 12 --seed 2691343690239311708 --replay-vcd fault.vcd
```

The `FaultHuntPipeline` batch replay example above intentionally fails with `E_SIM` at cycle 5
and writes the failing trajectory waveform to `fault.vcd`.

Batch runs print the selected backend, batch size, cycle count, seed and final 64-bit digest.
The default `--backend auto` routes deterministic runs using the measured CPU/GPU crossover,
available device, instance-family shape and compiler cache. A compatible single trajectory of
1,000 cycles or more selects `cpu-jit`. Use `--backend cpu-jit` to force native compilation.
For a single trajectory, `--backend cpu-simd` selects family SIMD when at least four
compatible sibling subtrees can share a program. `--cpu-mode batch` forces the ordinary tile
and `--cpu-mode family` requires that subtree mapping. Use `--backend cpu-ref` for a two-state
reference comparison, or `--backend gpu-cuda --gpu-mode batch|family` to select a CUDA kernel.
`--gpu-cache-dir` overrides `SYL_CUDA_CACHE_DIR`. The cache defaults to
`$XDG_CACHE_HOME/syl/cuda` or the system temporary directory's `syl-cuda-cache`. Use
`--no-gpu-cache` for an isolated cold run. The optional `SYL_CUDA_ARCH` selects an nvcc target
such as `sm_86` or `native`.

Without batch options or an explicit backend, a single trace uses four-state simulation and
displays cycles and final output bits. An explicit backend selects deterministic inputs even
for one lane, unless you request a direct trace with `--stimulus`, `--vcd` or simulation
models. Direct traces accept `--backend auto` or `--backend cpu-ref`. Batch size, seed, thread
count, CPU or GPU mode, GPU cache controls and failure replay all conflict with direct traces.
`--strict-unique` and `--fail-on-x` require four-state reference execution. An assertion
failure in a batch reports the failing lane, global stimulus step, hierarchy and assertion
source span. With `--replay-vcd` it also writes that trajectory's waveform, starting with the
settled inputs and signals before the first stimulus step.

## Project manifests

```toml
[project]
name = "example"
version = "0.1.0"
edition = "2026"

[paths]
workspace_roots = ["src"]
std_roots = ["../stdlib"]
package_roots = ["../packages"]
opaque_summaries = ["vendor.json"]
```

Both tables are optional. Omitted workspace roots default to the manifest's directory.
Explicit `[]` stays empty. Other lists default to empty. Paths resolve relative to the
manifest directory, with existing paths canonicalized and absent paths normalized lexically.
Unknown keys, blank names, and blank paths fail with structured project errors. The root
project's version and edition are informational. A dependency must declare a package name and
an exact semantic version. Include `schema_version = 1` before any table when listing
dependencies or IP files or setting `project.exports`. Only the root project may configure
standard roots, package roots and trusted opaque summaries. Ordinary compilation checks
existing pins offline. Use `sylc deps update` to create or deliberately refresh `syl.lock`
after reviewing changes.

`--manifest` loads that file directly. Otherwise, discovery walks upward from each input, or
from the current directory when no inputs are supplied. For Syl sources, inputs that discover different
manifests require an explicit `--manifest`. If exactly one manifest is found, it configures
the invocation, including inputs that have no manifest. Without a manifest, the current
directory is the workspace root. Without positional inputs, the manifest's workspace roots
become inputs. Absent or empty roots produce a clear error.

For `import-sv` and `csr`, run from the consuming project to check declared dependency IP
against its lock. Running inside the dependency itself uses the dependency's manifest.
From outside both projects, use `--manifest` to select a consumer of a sibling package.
A containing project or a local wrapper supplied with the vendor sources can also identify
the consumer. A stale consumer lock blocks that operation even when the vendor lock is fresh.
Output paths do not participate in project discovery.

Opaque summaries use `.json` or `.toml` with `schema_version = 1` and a `summaries` array.
They load through `AnalysisHost::load_manifest_opaque_summaries()` so the CLI does not own
their codec or depend on semantic internals. Save the following JSON document as `vendor.json`
for the manifest above.

```json
{
  "schema_version": 1,
  "summaries": [{
    "kind": "precompiled_cell",
    "callable": "VendorLatch",
    "driven_fields": ["y"],
    "latency_class": "sequential",
    "trust_boundary": "trusted_precompiled"
  }]
}
```

## Diagnostics

Human diagnostics include codes, file/line/column locations, source snippets, carets, and
related notes with tilde underlines. Tabs expand to four spaces, and columns count Unicode
scalars. Unknown sources retain the message without a fabricated location. Output is
deterministic and has no ANSI color sequences.

Stdout output depends on the command, such as emitted SystemVerilog, test summaries,
dependency graphs, capabilities, explanations, or reports, and stdout may accompany a failure.
With `--diagnostics-format json`, every command after CLI parsing writes one schema v1 JSON
document to stderr, including on successful checks and on project or emission errors.

```json
{"schema_version":1,"diagnostics":[]}
```

For automation, `--machine` also covers parsing failures. Read the
[command result](../../api/cli-result-v1.schema.json) from stderr and confirm that
`exit_code` agrees with the process status. Usage errors return 2. For native tests,
`sylc --machine test --json` writes a [versioned report](../../api/native-test-v1.schema.json)
to stdout with `PASS`, `FAIL` or `NO_TESTS`. Test plans have a separate report format.

Each diagnostic has `severity`, nullable `code` and `source`, `message`, nullable `location`,
and a `related` array. Severity is `error`, `warning`, `information`, or `hint`. A location
contains `file`, `uri`, raw zero-based `byte_start` and `byte_end`, and one-based
`start_line`, `start_column`, `end_line`, `end_column`. Related entries contain `message` and
nullable `location`.

Project errors use `E_MANIFEST_PARSE`, `E_MANIFEST_INVALID`, `E_OPAQUE_SUMMARY_PARSE`,
`E_OPAQUE_SUMMARY_INVALID`, or `E_PROJECT`, with source `syl_session` and no location.
Dependency errors use `E_DEPENDENCY` for declaration or resolution failures,
`E_DEPENDENCY_LOCK` for missing, invalid, or stale `syl.lock` pins, `E_DEPENDENCY_CONFLICT`
for conflicting package versions or sources, `E_DEPENDENCY_CYCLE` for cyclic package
dependency graphs, and `E_DEPENDENCY_FETCH` for Git snapshot fetch failures. CLI
normalization, explanation lookup, emission, simulation, and output errors use `E_CLI`,
`E_EXPLAIN`, `E_EMIT`, `E_SIM`, and `E_IO`. Clap usage and help errors occur before command
dispatch, emit plain text, and usage errors exit with status 2.

## Local workflow

Run `sylc init` or `sylc new demo` for a counter with a self-checking harness. The
starter ignores generated waveforms, the local dependency cache, the build directory and
default `target/syl-formal/` jobs. Keep `syl.lock` with the project sources. Use
`sylc check`, `sylc fmt --check`, and `sylc test` from the project.
`sylc fmt [FILE_OR_DIR ...]` recursively formats explicit paths or the manifest roots. Outside
a project it defaults to the current directory.

Test cells use names starting with `Test` or `test_`, one clock, and optional resets. All
other inputs are errors. Each case gets a fresh native simulator, and dependency-private test
cells are skipped. `--reset-cycles 1 --cycles 16` specifies the defaults. Here `--cycles`
counts cycles after reset, so a passing default run reports 17 cycles. `--filter NAME` selects
by substring. `--json` writes a machine-readable summary including captured logs, elapsed
microseconds, and the first assertion failure to stdout. Failures and empty selections exit
nonzero. `sylc test --plan FILE` runs a [schema v1 test plan](../../api/test-plan-v1.schema.json)
with a top, parameter bindings, seeded inputs, clocks, resets, steps, monitors, scoreboards and
coverage bins. See [examples/verification/skid_test.json](../../examples/verification/skid_test.json).
Use [`observe` aliases](../../docs/verification-protocol.md#put-a-read-into-a-test-plan) to read
internal state and check it alongside top outputs. With `test`, `--instance FILE` requires
`--plan`. It checks the plan against a saved concrete top and effective parameters.

```sh
sylc test examples/std/skid.syl --plan examples/verification/skid_test.json --replay skid.json
sylc sim examples/std/skid.syl --top SkidBuffer --param T_WIDTH=8 --stimulus skid.json
```

`--plan` excludes `--cycles`, `--reset-cycles` and `--filter`. Override the plan seed with
`--seed`. Use `--minimize` with `--replay FILE`
or `--case-out FILE` to shrink a failing assertion or mismatch. A
`plan_only` verdict requires the original plan. `--failure-vcd FILE` writes a waveform through
the failing sample on failure.

Use `--case-out case.json` to preserve the input identity, concrete parameters and expected
failure alongside the recorded steps. Run `sylc replay design.syl --case case.json` to
check the first failure against the saved case. Success means the same failure occurred.
Use `sylc trace design.syl --case case.json --vcd failure.vcd` to connect the verified
waveform to the source. See the [case schema](../../api/test-case-v1.schema.json).

`--std-root` and manifest roots override implicit standard library lookup. `--no-std` disables
discovery, including `SYL_STD_ROOT` and the embedded cache.
