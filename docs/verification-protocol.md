# Verification from a Host Language

Syl supports three structured JSON protocols so external drivers, test harnesses, and CI pipelines can verify hardware designs without modifying RTL source files:

1. **Interactive four-state simulation (`sylc sim --interactive`)** keeps a live four-state simulator open over standard I/O, letting a host program inspect internal wires and memories and compute each step's inputs dynamically from observed circuit state.
2. **Declarative test plans (`sylc test --plan`)** run deterministic clock and reset schedules with cycle-accurate monitors, scoreboards, coverage bins, and internal `@alias` signal observations.
3. **External formal properties (`sylc prove --properties` / `sylc cover --properties`)** check temporal invariants across all legal input sequences or synthesize witness traces for reachability goals.

To inspect the protocol contracts supported by an installed compiler binary, run `sylc capabilities --json`. Under `commands`, each subcommand advertises its flags, output formats, and protocol descriptors—specifically `sim.interactive_protocol`, `test.plan_input`, `prove.properties_input`, and `cover.properties_input`—with JSON Schema paths rooted at the Syl source tree.

## Run a simulation over standard I/O

Launch `sylc sim --interactive` from the repository root as a child process with dedicated `stdin`, `stdout`, and `stderr` pipes, passing each CLI flag as a separate argument. In the example below, `CheckedSkid` instantiates an internal skid-buffer cell named `buffered` without exposing extra debug ports:

```sh
sylc sim examples/formal/checked_skid.syl --top CheckedSkid --interactive
```

When the simulator finishes elaborating the design and loading memory images, it writes a single-line JSON greeting to `stdout` with `"schema_version": 1` and `"event": "ready"`:

- **`top` and `ports`**: `top` names the elaborated root module that anchors hierarchical signal paths. Each entry in `ports` describes a physical top-level pin with `name`, bit `width`, `direction` (`"in"`, `"out"`, or `"inout"`), a `clock` boolean, and a `reset` polarity (`"high"`, `"low"`, or `null`). Clocks start low (`0`); the host client drives reset sequences and data inputs explicitly.
- **Configuration digests and runtime flags**: `source_sha256` (64 lowercase hex digits) fingerprints the resolved source modules, top module, and parameter values; `memory_sha256` (64 lowercase hex digits) fingerprints initialized memory state after loading hex files and `--mem-init` overlays; and `strict_unique` and `fail_on_x` report the active runtime checking modes as booleans.

The interactive wire protocol is strictly synchronous (`max_in_flight = 1`): write one UTF-8 JSON object terminated by `\n` (`LF`), flush `stdin`, and read one complete `\n`-terminated JSON reply line from `stdout` before sending the next request. Drain `stderr` concurrently (or redirect it to a file) so diagnostic output never blocks the child process.

```jsonl
{"op":"signals","prefix":"buffered.","limit":4}
{"op":"describe","paths":["buffered.head","down_payload"]}
{"op":"step","drive":{"rst":"1","up_valid":"0","up_payload":"0","down_ready":"0"},"clocks":["clk"]}
{"op":"step","drive":{"rst":"0","up_valid":"1","up_payload":"10001"},"clocks":["clk"]}
{"op":"step","drive":{"up_payload":"100010"},"read":["buffered.full","buffered.push"]}
{"op":"step","clocks":["clk"],"expect":{"buffered.full":"1","down_payload":"10001"}}
{"op":"peek","read":["buffered.head","buffered.tail","buffered.full","buffered.push"]}
{"op":"close"}
```

After discovering internal signals under `buffered.` and resetting the design, request 4 clocks the first byte (`10001`, decimal `17`) into the buffer while `down_ready` holds the downstream channel stalled. Request 5 drives the second byte (`100010`, decimal `34`) without listing `clocks`, settling combinational logic alone and returning `buffered.full = "0"` and `buffered.push = "1"`. Request 6 then pulses `clk` and verifies `buffered.full = "1"` alongside `down_payload = "10001"`, and request 7 (`peek`) reads the settled internal registers without advancing simulation time:

```json
{"ok":true,"step":4,"cycle":3,"values":{"buffered.head":"00010001","buffered.tail":"00100010","buffered.full":"1","buffered.push":"0"}}
```

Every client line conforms to the [interactive request schema](../api/sim-interactive-request-v1.schema.json), and the `ready` greeting, replies, and error envelopes conform to the [interactive response schema](../api/sim-interactive-response-v1.schema.json). Clients should ignore unrecognized response fields for forward compatibility and spawn a fresh process whenever starting an independent simulation trajectory.

### Find and sample signals

| Operation | Request fields | Successful reply payload |
| --- | --- | --- |
| `signals` | Optional `prefix`, `offset`, and `limit` | `signals` array in design order plus `next_offset` (`null` at end) |
| `describe` | `paths` array | Resolved `signals` metadata in request order |
| `step` | Optional `drive`, `clocks`, `repeat`, `read`, and `expect` | `step`, `cycle`, and `values` keyed by the requested path spellings |
| `peek` | `read` array (requires at least one completed `step`) | `step`, `cycle`, and `values` with counters unchanged |
| `memory` | `path`, `address`, and optional `count` (valid immediately after `ready`) | Addressed `words`, memory dimensions, and unchanged counters |
| `close` | `"op": "close"` only | `{"ok":true}` followed by clean process exit |

Each entry returned by `signals` or `describe` carries its full hierarchical `path`, bit `width`, `kind` (`"port"`, `"register"`, or `"signal"`), and a nullable `source` span. When available, `source` provides a `syl-module:` `uri`, half-open UTF-8 byte offsets (`byte_start`, `byte_end`), and a half-open `range` whose `start` and `end` use zero-based `line` and UTF-16 `character` coordinates.

`signals` and `describe` are available immediately after `ready`, before the first `step`:

- **Paginated discovery**: `signals` accepts an optional `prefix` (starting at `ready.top` or immediately below it), `offset` (default `0`), and `limit` (`1` to `256`, default `128`). Pass the returned `next_offset` with the identical `prefix` to fetch subsequent pages until `next_offset` is `null`.
- **Path resolution**: `describe`, `read`, and `expect` accept the full `path` from `signals`, a canonical root path from `sylc instance`, an unambiguous top-relative path such as `buffered.head`, or a physical top port such as `down_payload`. Construct full prefixes from `ready.top` rather than a bare cell name (since `ready.top` may include a module qualifier), and re-resolve paths whenever changing top modules, parameters, or source files. Reply `values` preserve the exact key strings sent in the request, and ambiguous suffixes (for example, when `buffered.valid` and `buffered.$local.valid` both exist) are rejected.
- **Writable pins**: `drive` accepts only non-clock physical top-level `in` and `inout` ports. Toggle clocks exclusively through `clocks`; internal registers and wires are read-only.

Wire values, evaluation order, and payload limits follow strict four-state rules:

- **Four-state bit strings**: values are non-empty MSB-first strings over `0`, `1`, `x`, and `z`. Known two-state strings (`0` and `1` only) shorter than the target signal are zero-extended on the left, whereas values containing `x` or `z` must match the signal's exact bit width. `expect` compares all four states literally (`0`, `1`, `x`, `z`), and host helpers converting bit strings to integers should check for `x`/`z` bits explicitly.
- **Step evaluation order**: each iteration applies all `drive` updates together, settles combinational logic, and then pulses all listed `clocks` simultaneously through a rising edge and falling edge. Driven inputs hold their values across steps until driven again. Omitting `clocks` (or sending an empty `step`) performs a combinational settle with no explicit clock pulse, though settling can still trigger asynchronous resets or logic-generated clocks.
- **Repeats and counters**: `repeat` defaults to `1` (`1` to `100,000`). DUT assertions execute on every repeated iteration, while `read` and `expect` sample the final settled state. `step` counts attempted step iterations starting at `1`; `cycle` counts committed edge groups containing a rising clock edge (including generated clocks). If an assertion trips before an attempted clock edge commits, the error reply reports `error.attempted_cycle`.
- **Request size caps**: each request line is at most `1 MiB` before `LF`. Any name list or value map holds at most `4,096` entries, and the combined bit widths of all bound `drive`, `read`, and `expect` targets may not exceed `8,388,608` bits per request. List each path spelling at most once per field, reference each underlying signal at most once in `expect`, and avoid duplicate JSON object keys.
- **DUT logs and `select unique` warnings**: when a `step` executes `log(...)` statements, the reply attaches `logs` and `logs_truncated` (retaining up to `128` complete entries and `64 KiB` across repeats, even on terminal failures). Overlapping guards in `select unique` attach `warnings` and `warnings_truncated` (up to `64` entries and `64 KiB`, each containing `code: "W_SIM_UNIQUE"`, `path`, `cycle`, `message`, and nullable `location`). Subsequent `peek` calls omit both logs and warnings.

### Read memory before and after a write

The `memory` operation inspects addressable `mem` arrays directly without settling logic or advancing step counters. Start an interactive session on the parameterized four-entry synchronous FIFO:

```sh
sylc sim examples/std/fifo.syl --std-root examples/std --top SyncFifo --param T_WIDTH=8 --param DEPTH=4 --interactive
```

After reading `ready`, send the following sequence one line at a time:

```jsonl
{"op":"memory","path":"storage","address":0}
{"op":"step","drive":{"rst":"1","push":"0","pop":"0","wdata":"0"},"clocks":["clk"]}
{"op":"step","drive":{"rst":"0","push":"1","wdata":"10001"},"clocks":["clk"]}
{"op":"memory","path":"storage","address":0,"count":4}
{"op":"peek","read":["count","rdata"]}
{"op":"close"}
```

The initial `memory` read at `step = 0, cycle = 0` returns `"words": ["xxxxxxxx"]`. After resetting the FIFO and pushing `0x11` (`10001`), the four-word `memory` read at step 2 shows address `0` populated and addresses `1..=3` still uninitialized, while the subsequent `peek` leaves `step` and `cycle` at `2`:

```json
{"ok":true,"step":2,"cycle":2,"path":"SyncFifo.storage","canonical_path":"std.fifo.SyncFifo.storage","width":8,"depth":4,"address":0,"words":["00010001","xxxxxxxx","xxxxxxxx","xxxxxxxx"]}
```

`memory` resolves storage declarations by exact memory path: the reply echoes both `path` (rooted at `ready.top`) and `canonical_path` (rooted at the module-qualified top), and requests accept either spelling or the unique top-relative path formed by stripping `<ready.top>.`. (`signals` lists wires, ports, and registers rather than memory words.)

`address` is a zero-based unsigned 32-bit word index, and `count` defaults to `1` (`1` to `256`). The requested word range `[address, address + count)` must fit within `0..depth` and span at most `8,388,608` bits, returning full-width MSB-first words in ascending address order; out-of-range slices return a non-terminal `invalid` error. You can issue `memory` reads immediately after `ready` to inspect preloaded hex images and `--mem-init` overlays. Neither accepted nor rejected `memory` reads settle the circuit, pulse clocks, trigger `--fail-on-x`, or satisfy `peek`'s requirement for a prior completed `step`.

### Handle failures and shutdown

Check `ok` on every reply. Whenever `ok` is `false`, the response includes `terminal`, `step`, `cycle`, and an `error` object carrying `code`, `phase`, and `message`:

- **Recoverable validation rejections (`terminal: false`)**: malformed or out-of-range requests return `code: "invalid"` in `phase: "validate"` without mutating circuit state or counters, allowing the client to fix the request and continue.
- **Terminal simulation failures (`terminal: true`)**: runtime faults, failed DUT assertions, and `expect` mismatches return `code` `"runtime"`, `"assertion"`, or `"mismatch"` (with mismatches adding `path`, `expected`, and `actual`) and close the session immediately. When source coordinates exist, `error.location` reports a `syl-module:` URI, half-open UTF-8 byte offsets, and 1-based `line` and Unicode-scalar `column` numbers (local filesystem paths appear in `stderr` compiler diagnostics).

Two CLI flags tighten runtime checking: `--strict-unique` promotes overlapping `select unique` guards from `W_SIM_UNIQUE` warnings to terminal `runtime` errors, and `--fail-on-x` rejects indeterminate assertions while checking top-level outputs for `x`/`z` bits after every iteration (if the final sample also violates an explicit `expect`, the `mismatch` error takes precedence).

Validate session shutdown by checking the final reply, `stdout` framing, and process exit code together:

| Session termination | Final `stdout` reply | Exit code |
| --- | --- | ---: |
| `{"op":"close"}` | `{"ok":true}` | `0` |
| Clean `stdin` EOF | No additional reply line | `0` |
| Terminal failure (`terminal: true`) | The terminal error object (send no `close`) | `1` |

Every valid session ends with a trailing `LF` followed immediately by `stdout` EOF with zero extra bytes. Enforce timeouts on reply reads, `stdout` EOF, and process exit; treat timeouts, truncated lines, trailing bytes, signal termination, or unexpected exit codes as verification failures. Compilation or flag errors before `ready` write diagnostics to `stderr` and exit non-zero without printing a greeting. If an I/O fault drops a reply mid-session, replay the accepted request prefix in a fresh simulator process rather than retrying an in-place clock step that could advance the design twice.

Pass `--diagnostics-format json` when you want structured JSON diagnostics on `stderr`. Interactive mode is incompatible with `--machine`, fixed `--cycles`, `--stimulus`, `--vcd` / `--replay-vcd`, batch/backend/thread/seed/GPU options, and external or reference models. You may pass `--instance` in place of `--top` and `--param`; project `--resource` bindings and `--mem-init` overlays load before `ready` is emitted.

## Record and verify a session

The official [host-language bindings](../bindings/README.md) record and replay interactive transcripts using a portable JSON Lines format. Both recording and verification select the target design explicitly (such as `examples/formal/checked_skid.syl` with top `CheckedSkid`) and write to a fresh file path—recording never overwrites an existing file:

| Host binding | Record a live `design` session | Replay and verify on a fresh simulator |
| --- | --- | --- |
| [Python](../bindings/python/README.md#recording-and-replaying-portable-sessions) | `with design.sim(record=path) as dut:` | `design.replay_session(path)` |
| [Rust](../bindings/rust/README.md#error-handling-and-portable-session-recordings) | `let mut dut = design.simulator().record(&path).open()?;` … `dut.close()?;` | `design.simulator().replay(&path)?` |
| [Scala](../bindings/scala/src/main/scala/syltest/SessionExample.scala) | `design.sim(record = Some(path)) { dut => dut.reset() }` | `design.replaySession(path)` |

Replay returns a structured report whose `failure` field captures any reproduced terminal error, so negative tests expecting an assertion failure or mismatch can be recorded and verified deterministically.

In Scala (`path: java.nio.file.Path`), the `design.sim` block closes the session automatically on exit. With `sylc` on `PATH` (or `SYLC` pointing to the binary) and fresh output filenames, run the end-to-end recording and replay suite from the repository root:

```sh
(
  cd bindings/scala &&
  sbt -batch \
    'runMain syltest.SessionExample record skid_test.jsonl' \
    'runMain syltest.SessionExample verify skid_test.jsonl' \
    'runMain syltest.SessionExample record-failure skid_failure_test.jsonl' \
    'runMain syltest.SessionExample verify skid_failure_test.jsonl'
)
```

Both sessions push `17` and `34` into `CheckedSkid` while downstream ready is low; the second run intentionally asserts `buffered.full == 0`. Replay reports `pass` for `skid_test.jsonl` and `mismatch` for `skid_failure_test.jsonl`, each completing nine requests at cycle 3.

Every line in a session recording is a `\n`-terminated UTF-8 JSON object conforming to the [session record schema](../api/session-record-v1.schema.json) in strict three-part order:

1. **Header**: `{"kind": "syltest.session", "schema_version": 1, "ready": <greeting>}`, preserving the complete `ready` object including any extra fields.
2. **Exchanges**: one `{"request": <req>, "reply": <res>}` line for each accepted interaction (including step-0 `memory` reads and any explicit initial empty `step` present in older recordings), omitting `close` and recoverable `terminal: false` rejections. If a `terminal: true` error occurs, it appears as the final exchange.
3. **Footer**: `{"end": <exchange_count>}`, written only after [verifying clean process shutdown](#handle-failures-and-shutdown). Zero exchanges (`{"end": 0}`) are valid, and no bytes may follow the footer's trailing `LF`.

To verify a recording, spawn a fresh `sylc sim --interactive` process with the target design arguments, require an exact JSON value match on `ready` (ignoring object key order while preserving JSON types so `false` never matches `0`), and replay each recorded `request` while verifying exact JSON equality on every `reply`—including exact recurrence of any terminal failure. Finally, confirm the `end` exchange count, trailing `LF`, clean file EOF, and child exit code. Session replay verifies the simulator transcript; re-run the host test program itself whenever you also want to execute host-side callbacks and custom language assertions.

## Put a read into a test plan

Declarative test plans ([test plan schema](../api/test-plan-v1.schema.json)) can inspect and assert on internal hierarchy signals without modifying top-level ports by declaring read-only `observe` aliases. Save the following plan as `skid_plan_test.json`:

```json
{
  "schema_version": 1,
  "top": "CheckedSkid",
  "clocks": {"clk": {"period": 1}},
  "resets": {"rst": {"ticks": 1}},
  "observe": {"first": "buffered.head", "second": "buffered.tail", "full": "buffered.full"},
  "steps": [
    {"drive": {"up_valid": 0, "up_payload": 0, "down_ready": 0}},
    {"drive": {"up_valid": 1, "up_payload": 17}},
    {"drive": {"up_payload": 34}, "expect": {"@first": 17, "@second": 34, "@full": 1, "down_payload": 17}}
  ]
}
```

Execute the plan with JSON output enabled:

```sh
sylc test examples/formal/checked_skid.syl --plan skid_plan_test.json --json
```

On success, the JSON report includes `observations.first.value` equal to `"00010001"` at zero-based `tick: 2`, `cycle: 3`, `phase: "post"`. Each entry in `observations` records the resolved `path`, `width`, `value`, `tick`, `cycle`, and `phase` (`"drive"`, `"pre"`, `"rising"`, `"falling"`, or `"post"`) captured at test completion or at the earliest failure (end-of-test check failures record the final `"post"` sample, and samples reflect the original failing run even when counterexample minimization shortens the replay). When a plan declares no `observe` aliases, `observations` is omitted.

You can also validate a test plan against a locked concrete instance manifest:

```sh
sylc instance examples/formal/checked_skid.syl --top CheckedSkid --out skid_instance_test.json
sylc test examples/formal/checked_skid.syl --plan skid_plan_test.json --instance skid_instance_test.json --json
```

`sylc test --instance` requires `--plan` (omitting `--plan` or passing a non-concrete template emits `E_CLI`). The compiler validates the saved instance and its resource bindings, then verifies that the plan and instance resolve to the same top module and effective parameter values—allowing an unambiguous short name to match a qualified module name and an omitted default to match the same explicit value, while requiring the plan itself to remain self-contained (mismatches emit `E_TEST_PLAN`).

In Rust, `TestBench::run` and `run_with_failure_vcd` evaluate all plan checks and return `syl_sim::bench::TestReport`. To capture `observe` samples as well, call `let result = bench.run_observed(options, None)?` (or pass `Some(&mut writer)` to record a failure VCD), which returns an `ObservedReport` pairing `result.report` with `result.observations` and serializes to the identical flat JSON layout produced by `sylc test --json`.

Keep these rules in mind when authoring observed test plans:

- **Alias syntax and roles**: give each alias an ASCII identifier and reference it as `@name` inside step `expect` maps, `wait.until` predicates, monitor expectations, scoreboard `port` targets, or observer `when` guards. An alias pointing to a top-level input port may be observed or tested in a `when` guard, whereas checked expectation targets must be non-input signals or outputs. Declaring an `observe` alias without checking it does not increment the check count. Continue using physical top ports for `drive`, random stimulus, clock/reset schedules, and ready/valid handshakes.
- **Sampling timing and completion rules**: clocked monitors, scoreboards, and coverage bins sample immediately before a scheduled rising clock edge (clocked scoreboards skip cycles while their reset domain is active), unclocked observers sample after combinational logic settles, and step `expect` checks run at the end of each completed step. Every declared monitor must trigger at least once, scoreboards must match their entire expected sequence, and coverage bins require at least one hit by default.
- **Value literals and plan limits**: plans accept unsigned integers that fit the signal width, `bool` values for 1-bit signals, and exact-width bit strings. A plan file may be up to `4 MiB` and schedule up to `1,000,000` ticks (including full repeat timeouts).
- **Exporting failure cases**: pass `--case-out case_test.json` to bundle a failing run's `plan_json`, `seed`, and project inputs. Cases marked `plan_only` rely on internal plan predicates and replay via `sylc replay --case`, whereas raw `--replay` stimulus arrays drive top-level pins without evaluating internal `@alias` checks.

## Check a property without editing the circuit

External formal property files ([formal properties schema](../api/formal-properties-v1.schema.json)) let you prove safety assertions or search for reachability witnesses against unmodified Syl modules. Ensure `sylc`, SymbiYosys, Yosys, and Yices are on `PATH` (or pass `--solver z3` to use Z3), and save the following design in a fresh working directory as `register_test.syl`:

```syl
cell Register(clk: in Clock, rst: in Reset, d: in Bit) -> q: Bit {
    reg held: Bit reset(rst, 0)
    next held := d
    q := held
}
```

Save the property specification below as `delay_test.json` to assert that `q` always matches the value `d` held on the preceding active clock edge:

```json
{
  "schema_version": 1,
  "properties": [
    {"name": "delay", "kind": "assert", "expr": {"eq": [{"port": "q"}, {"past": {"port": "d"}}]}}
  ]
}
```

Run unbounded induction, bounded model checking, and reachability cover jobs into separate output directories:

```sh
sylc prove register_test.syl --top Register --properties delay_test.json --depth 6 --json --out-dir proof
sylc prove register_test.syl --top Register --properties delay_test.json --depth 6 --bmc --json --out-dir bounded
sylc cover register_test.syl --top Register --properties delay_test.json --goal q --depth 6 --json --out-dir cover
```

The three jobs report `"status"` values of `"proved"` ($k$-induction proof across all valid input traces), `"bounded"` (verified across 6 sampled clock edges including reset), and `"covered"` (synthesizing a trace that drives `q = 1`). Always supply a fresh `--out-dir` for each formal job.

### Build an expression

The formal flow targets single-clock designs with at most one synchronous reset, sampling properties immediately before each post-reset rising clock edge. Any property containing a `past` operator automatically skips the first active post-reset edge and requires at least two active post-reset samples.

Every AST node in `expr` or `enable` is a single-key JSON object:

| Expression node | Semantics |
| --- | --- |
| `{"port": "q"}` | Physical top-level port other than a clock or reset |
| `{"bits": "101"}` | MSB-first bit-vector constant (here 3 bits wide) |
| `{"past": a}` | Value of expression `a` on the preceding active clock edge (nesting `past` is disallowed) |
| `{"not": a}` | Bitwise/boolean negation |
| `{"eq": [a, b]}`, `{"neq": [a, b]}` | Equality or inequality (`1` bit) over two operands of identical width |
| `{"and": [a, b]}`, `{"or": [a, b]}`, `{"implies": [a, b]}` | Boolean connectives over 1-bit operands |

Both the top-level `expr` and the optional `enable` guard on each property must evaluate to `1` bit:

- **Assumptions, assertions, and cover goals**: `assume` properties (including their `enable` guards) may read top-level input ports only, constraining the input traces considered by the solver. `prove` verifies all inline Syl assertions together with JSON `assert` entries (requiring at least one assertion across both sources and rejecting `cover` entries). `cover` requires exactly one reachability target chosen from `--goal`, `--cover-stream`, or a single `"kind": "cover"` property. Because restrictive assumptions or an unreachable `enable` guard can make an assertion hold vacuously, pair conditional proofs with a `cover` job under the identical assumptions to confirm the precondition is reachable.
- **Document bounds**: a property file may occupy up to `64 KiB` and define `1` to `64` unique property names matching `[A-Za-z_][A-Za-z0-9_]{0,63}`. Operands range from `1` to `4,096` bits wide, each expression tree spans at most `32` levels (including the root), and the file may contain up to `1,024` total expression nodes across all `expr` and `enable` trees.

### Give a cover goal a name

Named `"kind": "cover"` properties let you witness multi-cycle scenarios constrained by assumptions. Save the following specification as `capture_test.json`, where `hold_high` keeps `d` asserted after reset and `captured` requests a witness where `q` is high after `d` was high on the prior active edge:

```json
{
  "schema_version": 1,
  "properties": [
    {"name": "hold_high", "kind": "assume", "expr": {"port": "d"}},
    {"name": "captured", "kind": "cover", "enable": {"past": {"port": "d"}}, "expr": {"port": "q"}}
  ]
}
```

```sh
sylc cover register_test.syl --top Register --properties capture_test.json --depth 6 --json --out-dir capture
```

The solver returns `"status": "covered"`, `"cover_cycle": 3`, and `"goal": {"kind": "property", "name": "captured"}`: edge 1 applies synchronous reset, edge 2 establishes the post-reset history required by `past(d)`, and edge 3 witnesses `q = 1` with `past(d) = 1`. Once reachability is confirmed, run `sylc prove` on `delay_test.json` to verify the invariant across all input sequences.

### Reproduce an intentional failure

To trace a counterexample end to end, copy `delay_test.json` to `wrong_test.json` and change `"eq"` to `"neq"`. Running bounded model checking exits with status `1` (`"status": "failed"`) on the third rising edge and confirms `"native_replay": {"status": "reproduced"}`; you can then re-execute the counterexample witness directly in the native simulator:

```sh
sylc prove register_test.syl --top Register --properties wrong_test.json --depth 6 --bmc --json --out-dir bad
sylc replay register_test.syl --top Register --witness bad/counterexample.json --json
```

`sylc replay --witness` exits with status `0` when the recorded failure reproduces natively. The witness bundle embeds the job's canonical `properties.json`—compact UTF-8 with no trailing newline, ordering top-level keys as `schema_version`, `properties` and per-property keys as `name`, `kind`, `expr`, and optional `enable`—hashed by `properties_sha256`. Failing external properties report logical paths such as `property.delay` alongside byte offsets into that canonical `properties.json` (source-level `.syl` spans appear when an inline Syl assertion fails). Pass `--vcd` to `sylc replay --witness` to inspect the counterexample with `sylc trace`; note that replaying raw `stimulus.json` alone via `sylc sim` drives pin vectors without evaluating external host properties.

Always inspect the JSON report alongside the CLI exit status: `"proved"`, `"bounded"`, `"covered"`, `"failed"`, and `"unreached"` (a cover goal missed within `--depth`) represent concrete design verdicts, whereas `"unknown"`, `"timeout"`, `"missing_tool"`, and `"error"` report solver or environment outcomes (with `native_replay.status = "unavailable"` whenever no confirmed native counterexample exists).
