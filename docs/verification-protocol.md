# Verification from a host language

A test program can keep one four-state simulation open, inspect internal signals and
choose the next inputs from the results. Use a test plan for a repeatable schedule with
monitors or scoreboards. To ask whether a predicate holds for every input allowed by
the assumptions, run a separate formal job.

Run `sylc capabilities --json` to check the installed compiler. The entries under
`commands` describe each command's flags and output conditions. Look for
`sim.interactive_protocol`, `test.plan_input` and `prove.properties_input` or
`cover.properties_input` on the corresponding command objects. Schema paths are
relative to the Syl source tree.

## Run a simulation over standard I/O

From the repository root, start one child process with its own stdin, stdout and
stderr pipes. Pass arguments individually. The design in this example has a child
called `buffered` and no extra debug ports.

```sh
sylc sim examples/formal/checked_skid.syl --top CheckedSkid --interactive
```

Read the first stdout line. Expect an object with `"schema_version":1`,
`"event":"ready"`, `top` and `ports`. The actual `top` is the root of all signal paths.
Each port has a physical `name`, a bit `width`, a `direction` of `in`, `out` or `inout`,
a `clock` boolean and a `reset` polarity of `high`, `low` or `null`. The initial clock
levels are low. The client is responsible for reset and the other inputs.

The greeting also identifies the configuration. `source_sha256` covers the source
modules, selected top and parameter values. `memory_sha256` identifies initialized
memories after loading images and overlays. Both are 64 lowercase hex digits.
`strict_unique` and `fail_on_x` are booleans.

Send these records **one at a time**. Write a UTF-8 JSON object followed by LF,
flush, then read one complete reply line before sending the next request. Keep
stderr separate and drain it concurrently or send it to a file.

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

The fifth request applies the second byte without an explicit clock pulse. It
returns `buffered.full=0` and `buffered.push=1`. The sixth request pulses the clock
and checks the buffered output. The next `peek` reads the same settled state.

```json
{"ok":true,"step":4,"cycle":3,"values":{"buffered.head":"00010001","buffered.tail":"00100010","buffered.full":"1","buffered.push":"0"}}
```

The [request schema](../api/sim-interactive-request-v1.schema.json) describes each
client line. The [response schema](../api/sim-interactive-response-v1.schema.json)
covers the greeting, replies and errors. A client should ignore additional response
fields. Use a fresh process to start a new trajectory.

### Find and sample signals

| Operation | Request | Successful reply |
|---|---|---|
| `signals` | Optional `prefix`, `offset` and `limit` | Array `signals` in design order, plus `next_offset` |
| `describe` | `paths` array | Resolved `signals` in request order |
| `step` | Optional `drive`, `clocks`, `repeat`, `read` and `expect` | `step`, `cycle` and `values` keyed by the requested names |
| `peek` | `read` array after a completed step | Same fields as a step, with unchanged counters |
| `memory` | `path`, `address` and optional `count`, available immediately after `ready` | Addressed `words`, memory shape and unchanged counters |
| `close` | Only `op` | `{"ok":true}` and process exit |

Each signal entry includes the full `path`, `width`, `kind` (`port`, `register` or
`signal`) and `source`. A source has a URI, half-open UTF-8 byte offsets
`byte_start` and `byte_end`, and a half-open `range`. Its `start` and `end` use
zero-based `line` and UTF-16 `character` coordinates. An unavailable source is null.

A prefix can start at the root or just below it. By default, `signals` starts at
offset 0 and returns up to 128 entries. Use a limit of 1 to 256. Pass the
returned `next_offset` unchanged with the same prefix to continue. A null
cursor ends the list. Discovery and description work before the first step.

For `read`, `expect` and `describe`, use the full `path` returned by `signals`,
a unique top-relative path such as `buffered.head`, or a physical top port
such as `down_payload`. A full path can also use the canonical root from
`sylc instance`. Avoid constructing a prefix from a short cell name because
the selected root may include the module path. Read keys retain the requested
spelling. The resolver rejects ambiguous paths. For example, `buffered.valid`
and `buffered.$local.valid` can refer to different signals.
Resolve names again after changing top, parameters or source. Use `drive` only
for physical top inputs and inouts other than clocks. Drive clocks through
`clocks`. Internal signals are read-only.

- Use nonempty strings over `01xz`, most significant bit first. Short known values
  are zero-extended. Values containing `x` or `z` require exact width. Expectations
  compare all four states literally. A client converting to an integer should
  reject unknown bits or explicitly choose how to handle them.
- Each iteration applies all drives together, settles combinational logic, then
  pulses the selected clocks together through a rising and falling edge. Inputs
  keep their values until driven again. Omitted `clocks` means no explicit pulse.
  Settling may still activate an asynchronous reset or generated clock.
- `repeat` defaults to 1 and accepts 1 through 100,000. DUT assertions run throughout.
  `expect` and `read` sample only the final settled state. Use `peek` for a pure read.
  An empty `step` still requests a settle.
- `step` counts attempted iterations starting at one. `cycle` counts committed groups
  with a rising edge, including generated-clock activity. An assertion can fail
  before the attempted edge commits. Read its `error.attempted_cycle` when present.
- A request may be at most 1 MiB before LF. Each name list or value map has at most
  4,096 entries. The sum of the bound widths of drives, reads and expectations is at
  most 8,388,608 bits per request. Use each name once per field and each signal at
  most once in `expect`. Reject duplicate object keys when constructing requests.
- A step with DUT log output also returns `logs` and `logs_truncated`, even on a
  terminal failure. The simulator retains a prefix of complete log entries per
  request across repeats, up to 128 entries and 64 KiB.
- Overlapping guards in `select unique` can add `warnings` and
  `warnings_truncated` to a step, including a terminal reply. Each warning has
  `code` (`W_SIM_UNIQUE`), `path`, `cycle`, `message` and a nullable `location`.
  The simulator retains up to 64 warnings and 64 KiB of encoded warning data
  per request. A later `peek` carries neither warnings nor logs.

### Read memory before and after a write

Start a separate session on the four-word synchronous FIFO.

```sh
sylc sim examples/std/fifo.syl --std-root examples/std --top SyncFifo --param T_WIDTH=8 --param DEPTH=4 --interactive
```

Wait for `ready` and exchange these records one at a time.

```jsonl
{"op":"memory","path":"storage","address":0}
{"op":"step","drive":{"rst":"1","push":"0","pop":"0","wdata":"0"},"clocks":["clk"]}
{"op":"step","drive":{"rst":"0","push":"1","wdata":"10001"},"clocks":["clk"]}
{"op":"memory","path":"storage","address":0,"count":4}
{"op":"peek","read":["count","rdata"]}
{"op":"close"}
```

The first reply contains `"words":["xxxxxxxx"]` with `step` and `cycle` both
zero. The fourth reply shows the written byte followed by three uninitialized
words. The next `peek` still reports step 2 and cycle 2.

```json
{"ok":true,"step":2,"cycle":2,"path":"SyncFifo.storage","canonical_path":"std.fifo.SyncFifo.storage","width":8,"depth":4,"address":0,"words":["00010001","xxxxxxxx","xxxxxxxx","xxxxxxxx"]}
```

Use the exact path of the memory declaration. The reply gives `path` rooted
at `ready.top` and `canonical_path` rooted at the fully qualified top. The
requested name must equal one of those or the unique relative name obtained
by removing `ready.top` and the following dot from `path`. `signals` lists
individual signals without memory words. `memory` takes an unsigned 32-bit
word address starting at zero. `count` defaults to 1 and accepts 1 to 256.
The whole range must fit in the memory and contain at most 8,388,608 bits.
The first read can inspect the initial contents after image loading and
overlays. It returns full-width words in increasing address order. An
out-of-range read returns `invalid`. Successful and rejected memory reads
leave the state and counters unchanged. They never settle the circuit, pulse
a clock or trigger `--fail-on-x`. A wire `peek` still requires a completed
`step`, even after a successful `memory` request.

### Handle failures and shutdown

Inspect `ok` on every reply. A negative reply contains `terminal`, `step`, `cycle` and
an `error` object with `code`, `phase` and `message`. A rejected request returns
`invalid` in the `validate` phase with `terminal=false`. Correct the request and
continue from the same state. A runtime error, DUT assertion or expectation
mismatch returns `runtime`, `assertion` or `mismatch` with `terminal=true`.
Preserve the first failing request and reply. A mismatch includes `path`,
`expected` and `actual`. When available, `error.location` gives a source URI,
half-open UTF-8 byte offsets and one-based `line` and `column`. Error columns
count Unicode scalar values. Interactive source and error URIs identify modules
with the `syl-module:` scheme. Use stderr diagnostics for local file paths.

Use `--strict-unique` to make overlapping guards a terminal runtime error.
`--fail-on-x` rejects indeterminate assertions and checks for unknown output
bits after every iteration. On the final sample, an explicit expectation
mismatch takes precedence over the unknown-output check.

After `ready`, check the last response, stdout and the process exit together.

| End of session | Last response | Required exit code |
|---|---|---|
| `close` | `{"ok":true}` | 0 |
| Clean stdin EOF | No additional reply | 0 |
| `terminal=true` | The error reply, without a subsequent `close` | 1 |

Require every expected reply and a final LF followed by stdout EOF with no
trailing bytes. Bound the wait for replies, EOF and process exit. A timeout,
truncated line, extra output, signal termination or any other exit code makes
verification fail, even when the last JSON value matches.

A startup failure can produce only a diagnostic on stderr. If a response is
lost, replay the accepted prefix and the failing request in a fresh process
with the same inputs, parameters and images. Retrying a pulse in place could
advance the circuit twice.

Use `--diagnostics-format json` for final diagnostics on stderr. Interactive mode
rejects `--machine`, fixed cycle counts, stimulus files, waveforms, batch controls,
explicit backends and external models. A saved instance can replace `--top` and
`--param`. Project resources and memory overlays apply before the session opens.

## Record and verify a session

The [language clients](../bindings/README.md) use the JSON Lines format below
to exchange recordings. Select the same design explicitly when recording and
verifying. For example, use `examples/formal/checked_skid.syl` with top
`CheckedSkid` in both processes. Choose a new file when opening the recording
session and close the session after the last check. Existing files are never
replaced.

| Client | Record with a selected `design` | Verify on a fresh session |
|---|---|---|
| [Python](../bindings/python/README.md#record-once-check-again) | `with design.sim(record=path) as dut:` | `design.replay_session(path)` |
| [Rust](../bindings/rust/README.md#failures-and-portable-recordings) | `let mut dut = design.simulator().record(&path).open()?;` then `dut.close()?;` | `design.simulator().replay(&path)?` |
| [Scala](../bindings/scala/src/main/scala/syltest/SessionExample.scala) | `design.sim(record = Some(path)) { dut => dut.reset() }` | `design.replaySession(path)` |

Each client returns a replay report whose `failure` field identifies a
reproduced terminal error. A verified recording can therefore contain a
failing assertion or mismatch.

In Scala, `path` is a `java.nio.file.Path`. The `sim` block closes the
session automatically. To try the full example from the repository root,
put `sylc` on PATH or set `SYLC` to its absolute path. Use new file names
for each run.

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

The two recordings are in `bindings/scala`. Both runs write 17 and 34
while the receiver stalls. The second deliberately expects `buffered.full`
to be zero. Verification reports `pass` for the first and `mismatch` for
the second, each after nine requests at cycle 3.

Write one UTF-8 object per line with an LF after every object, including the
last. The [record schema](../api/session-record-v1.schema.json) describes a
single line. Use exactly these records in order.

1. The header has `"kind":"syltest.session"`, `"schema_version":1` and `ready`
   containing the entire greeting, including any extra fields.
2. Each accepted interaction has `request` and `reply` containing the full wire
   objects. Omit `close` and recoverable rejections. A terminal failure, if
   present, must be the last exchange.
3. Write the footer only after [checking shutdown](#handle-failures-and-shutdown).
   It has just `end`, the number of exchanges including any terminal one.
   Zero exchanges are valid. No bytes may follow this line.

To verify a recording, start a fresh process with the caller's chosen arguments.
Require an exact greeting match, then send each recorded request and compare the
whole reply before continuing. Compare JSON values, ignoring object member
order and preserving types (`false` differs from `0`). A terminal failure must
recur exactly. Check the exchange count, final LF, clean end of file and the
fresh process's shutdown. Record accepted `memory` reads even at step zero.
Older recordings can include an explicit empty `step` before the first read.
Replay it exactly as recorded to preserve its settling effects and counters.
Truncated data, an altered observation or a missing failure invalidate the run.
Verification covers the recorded interactions. Run the original program again
to execute its callbacks and host-side assertions.

## Put a read into a test plan

Save this [plan](../api/test-plan-v1.schema.json) as `skid_plan_test.json`.
The `observe` entries introduce read-only names for this test. The port check
verifies the visible output alongside the internal state.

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

```sh
sylc test examples/formal/checked_skid.syl --plan skid_plan_test.json --json
```

A passing run returns `observations.first.value` equal to `00010001` at zero-based
tick 2, cycle 3, phase `post`. Each observation holds the full path, width, value,
tick, cycle and phase at completion or the first failure. The field is omitted
when no aliases are declared. The phase is `drive`, `pre`, `rising`, `falling`
or `post`. A failure during end-of-test checks uses the final `post` sample.
The sample reflects the original run, even if minimization shortens the replay.

To check the same plan against a saved concrete selection, run both commands
from the repository root.

```sh
sylc instance examples/formal/checked_skid.syl --top CheckedSkid --out skid_instance_test.json
sylc test examples/formal/checked_skid.syl --plan skid_plan_test.json --instance skid_instance_test.json --json
```

`test --instance` requires `--plan`. The compiler validates the saved instance
and its resource bindings, then compares the resolved module and all effective
parameter values. An unambiguous short name and the full name can match.
Omitting a default and writing the same value explicitly can also match. The
plan keeps its own spelling, parameters and defaults. The saved instance
cannot supply missing parameters or disambiguate a name. A mismatch between two
valid selections produces `E_TEST_PLAN`. Templates and `test --instance` without
a plan produce `E_CLI`.

Rust callers can keep using `TestBench::run` and `run_with_failure_vcd`.
Both check all plan conditions and return the original `syl_sim::bench::TestReport`.
To retain selected values, call `let result = bench.run_observed(options, None)?`.
The returned `ObservedReport` contains the usual `result.report` and one sample
per alias in `result.observations`. Pass `Some(&mut writer)` instead of `None` to
also capture a failure waveform. Serializing the whole result gives the same
flat JSON as the CLI. An empty observations map is omitted.

Choose an ASCII identifier for each alias. Use `@name` in a step expectation,
`wait.until`, a monitor expectation, a scoreboard's `port` or an observer's `when`
condition. An alias of a top input can be observed or used in a condition. It
cannot serve as the value being checked. Declaring an observation alone does
not count as a check. Use ordinary top ports for drives, random inputs, clock
and reset schedules and handshakes.

Clocked monitors, scoreboards and coverage sample before a scheduled rising
edge. A clocked scoreboard skips transfers during its domain's reset. Unclocked
observers sample after settling. Each monitor must trigger, scoreboards must
match their entire expected sequence and coverage bins require one hit by
default. Step expectations run at the end of each completed iteration. Plans
accept fitting unsigned integers, booleans for a single bit and exact-width bit
strings. A plan may occupy up to 4 MiB and schedule up to 1,000,000 ticks
including the full timeouts for repeated steps.

For an internal mismatch, use `--case-out case_test.json` to retain the complete
plan. A `plan_only` case requires rerunning its `plan_json` with the recorded
`seed` and project inputs. A `--replay` stimulus array can carry the drives and
clock pulses but cannot check that internal predicate.

## Check a property without editing the circuit

Run the following example in a fresh directory with `sylc`, SymbiYosys, Yosys
and Yices on PATH. Add `--solver z3` to select Z3. Save the circuit as
`register_test.syl`.

```syl
cell Register(clk: in Clock, rst: in Reset, d: in Bit) -> q: Bit {
    reg held: Bit reset(rst, 0)
    next held := d
    q := held
}
```

Save the [property document](../api/formal-properties-v1.schema.json) as
`delay_test.json`. It checks that the output equals the preceding sample of `d`.

```json
{
  "schema_version": 1,
  "properties": [
    {"name": "delay", "kind": "assert", "expr": {"eq": [{"port": "q"}, {"past": {"port": "d"}}]}}
  ]
}
```

```sh
sylc prove register_test.syl --top Register --properties delay_test.json --depth 6 --json --out-dir proof
sylc prove register_test.syl --top Register --properties delay_test.json --depth 6 --bmc --json --out-dir bounded
sylc cover register_test.syl --top Register --properties delay_test.json --goal q --depth 6 --json --out-dir cover
```

The three results are `proved`, `bounded` and `covered` respectively. The first is
an induction proof under the given assumptions. The second checks six sampled
edges, including reset. The third finds a trace that reaches `q=1`. Give every
job a new output directory.

### Build an expression

The formal engine uses one clock and at most one synchronous reset. It samples
properties before each rising edge after reset. Any property containing `past`
skips the first active edge and needs at least two active samples. Every
expression is an object with exactly one key.

| Form | Meaning |
|---|---|
| `{"port":"q"}` | Physical top port other than a clock or reset |
| `{"bits":"101"}` | Three-bit constant, most significant bit first |
| `{"past":a}` | Value of expression `a` on the preceding active edge |
| `{"not":a}` | Boolean negation |
| `{"eq":[a,b]}`, `{"neq":[a,b]}` | Equality or inequality of equally wide operands |
| `{"and":[a,b]}`, `{"or":[a,b]}`, `{"implies":[a,b]}` | Boolean operations on one-bit operands |

Replace `a` and `b` with expression objects. Nested `past` is invalid. The final
`expr` and optional `enable` must each be one bit. `enable` gates evaluation of
the property. An `assume` may read only inputs, including in its enable condition.
A proof checks assertions from the selected circuit and the file. It requires
at least one assertion across these two sources. A cover job
requires exactly one goal across `--goal`, `--cover-stream` and a property of
kind `cover`. Proof and bounded jobs reject cover properties.

Assumptions restrict the input traces the solver may consider. A disabled
assertion can pass vacuously. For a conditional check, also run a cover job
under the same assumptions to confirm the enabling condition is reachable.

Use 1 to 64 unique names matching `[A-Za-z_][A-Za-z0-9_]{0,63}`. The document
is limited to 64 KiB. Every value has 1 to 4,096 bits. An expression has at
most 32 levels, counting the root. The file may contain 1,024 expression nodes
in total, including enable expressions.

### Give a cover goal a name

To exercise the register under a specific condition, save this as
`capture_test.json`. The assumption keeps `d` high after reset. The cover
checks for a high output when `d` was high on the preceding active edge.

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

The result has `"status":"covered"`, `"cover_cycle":3` and
`"goal":{"kind":"property","name":"captured"}`. The first edge resets the
register and the second establishes the history needed by `past`. This trace
demonstrates reachability under the assumption. Prove the separate delay
assertion above to check every input sequence.

### Reproduce an intentional failure

Change `"eq"` to `"neq"` in a copy called `wrong_test.json`. The first command
should exit 1 with `failed` on the third rising edge. Run the second command
separately after checking `native_replay.status` is `reproduced`.

```sh
sylc prove register_test.syl --top Register --properties wrong_test.json --depth 6 --bmc --json --out-dir bad
sylc replay register_test.syl --top Register --witness bad/counterexample.json --json
```

The second command exits 0 if the same failure recurs. The witness includes
the property document. The report's `properties_sha256` covers the exact bytes
of the job's canonical `properties.json`, compact UTF-8 without a trailing
newline. The document uses field order `schema_version`, `properties` and each
property uses `name`, `kind`, `expr`, then `enable` if present.
A host assertion reports a path such as
`property.delay` and a byte range in that canonical file. Replaying only
`stimulus.json` through `sim` drives the circuit without checking the host
property. A waveform from `replay --vcd` can be inspected with `trace`.
Comparing witnesses against a Syl assertion location requires an assertion in
the Syl source.

Always read the JSON report when one is present, including on failure.
`unreached` means a cover goal was missed within the bound. `unknown`,
`timeout`, `missing_tool` and `error` do not establish a design verdict.
A solver failure with `native_replay.status=unavailable` has no confirmed native
reproduction. Invalid input can stop the command before a report is available.
