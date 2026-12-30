# syl_sim

## Responsibilities

`SimDesign::lower` specializes a chosen Syl cell into a word-level design and schedules its
combinational assignments. Dense IDs are deterministic within the same top, parameter bindings
and elaboration output.

## Inputs

`syl_elab::ElaborationOutput` supplies parametric hardware modules, and `SimDesign::from_hwir`
also accepts `syl_hw::ParametricHwDesign`. Pass a `BTreeMap<String, ParamValue>` of
`ParamValue::Nat` and `ParamValue::Bool` overrides or an empty map for the Syl defaults.
Required generics need explicit bindings. Source IDs in spans refer to the input compilation's
source database.

Select the top by canonical path or by a unique short name. Native simulation accepts external
tops, provided the caller supplies a model for each external instance. Specialization limits
the instance hierarchy to 512 levels including the top and charges up to 1,000,000 work units
across instances, ports, path lengths, items and generated scopes. A large generate loop can
exhaust this budget even with a shallow hierarchy. Exceeding either limit returns
`SimError::Invalid` before simulation.

## Outputs

The root instance owns the top ports. Every instance points to its canonical module and
evaluated bindings through a shared template ID indexing `families`. Members retain
independent signal and state IDs. Physical port names and Syl field paths are both available.
Signal, register and assertion IDs give direct access to the declaration or assertion span and
its elaboration expansion stack.

Use `SimDesign::from_hwir_with_bindings` to obtain the design together with `PhysicalBindings`
when joining Syl paths to generated RTL names and scopes.

## Allowed Dependencies

Normal direct workspace dependencies are `syl_elab`, `syl_hw` and `syl_span`. Test-only
dev-dependencies are `syl_emit`, `syl_sema` and `syl_syntax`. The CPU executor uses inline
packed words for widths through 64 bits and unsigned multiprecision arithmetic for larger
operands.

## Forbidden Dependencies

Normal dependencies exclude the SystemVerilog emitter (`syl_emit`), CLI and IDE services.
Those components live outside this layer, and `syl_emit` is restricted to test-only
dev-dependencies.

## Allowed Responsibilities

Specialization evaluates dimensions, expands generated scopes, connects ports and records
explicit memory read/write ports. Tarjan components diagnose feedback across cell boundaries.
When word-level dependencies introduce apparent feedback, specialization partitions fixed
reads, copies and bitwise AND, OR and XOR at connected slice boundaries. Each interval has an
executable assignment. Port connections align low bits, discard truncated high bits and
zero-extend narrower unsigned words. For an acyclic design, `comb_eval_order` lists assignment
IDs with their dependencies first. Registers and synchronous memory outputs break
combinational paths.

## Forbidden Responsibilities

Filesystem policy, command-line parsing, editor protocols, SystemVerilog emission and
launching application-specific extern models belong to callers. The library accepts supplied
stimuli, clock events and implementations of `ExternModel`.

## Public Surface Policy

The concrete arenas, source metadata and lowering entry point are shared with `Simulator`,
`bench` plans and `vcd` waveform consumers.

## Information retained during lowering

The existing hardware normalizer checks structure while leaving generated loops, conditions
and textual bounds open. EIR knows extern and defined cells, source-level placement names,
port declarations and clock/reset types. The exchange format carries these through to
specialization. Per-item origins retain in-place expansion frames. Register declarations and
next-state items describe the same state. Assertion triggers encode a reset mask and a negated
source condition. Interface ports are split into individual fields. Bundle data stays packed.

## Execution contract

- Packed signals are unsigned. Decimal literals have a minimum width of 32 bits and include a
  positive sign bit. They use signed arithmetic when both operands and the enclosing
  expression are signed. The destination supplies width, and assignment truncates the result.
  Concatenations place the first operand at the most significant end. Array index zero selects
  the least significant element.
- Priority select picks the first true guard in source order. Unique select carries the
  mutual-exclusion promise. An executor can diagnose overlapping guards. Source order defines
  the emitted mux chain. An unknown guard merges corresponding arm and fallback bits.
- `Zero` fills its context. `HighZ` fills it with `Z`. Each `inout` connection shares the
  overlapping low bits of the formal and the selected actual. Wider formal bits resolve their
  local drivers. Four-state consumers resolve shared nets and retain `X` for unknown data. A
  two-state executor must explicitly reject or declare its policy for unsupported `X`/`Z` and
  uninitialized reads.
- Propagate changed clock pins and their combinational dependencies before sampling. On
  coincident edges, registers, RAM ports and clocked extern models see the new pin levels and
  the old storage values. Commit the sampled updates together. A masked assertion fires when
  the reset is known inactive and the condition is known false.
- A synchronous reset takes effect on its clock edge. An asynchronous assertion samples the
  reset expression immediately. While reset is active, each rising clock edge samples that
  expression again. Release alone never samples the next value. An inactive-to-`X`/`Z` reset
  transition triggers the asynchronous process and samples the normal next value.
  `X`/`Z`-to-active samples the reset expression.
- In four-state mode, registers and synchronous RAM read outputs start unknown. RAM locations
  without an initialization image also start unknown. Enabled synchronous reads see the
  pre-write word on a same-address read/write edge. Disabled ports hold their state.
  Distributed reads observe committed writes during the next settle. Conflicting simultaneous
  writes have unspecified data. These contracts follow the standard pulse, skid buffer,
  arbiter, CDC, RAM and FIFO cells and their C++ reference harnesses.

## Host-driven JIT simulation

Use `JitStepper::new(&design)` for a persistent two-state CPU JIT. Construction returns an
error for an unsupported design or host. Inputs, registers and RAM start at zero with
explicit RAM initializers applied. The simulator controls the clock. Resolve physical
top port names once with `port`, then repeat these steps for a synchronous design.

1. Use `drive` for changing inputs. Inputs retain their last values between calls.
2. Call `settle_requests` and `read` the request. For a smaller first pass, construct
   the simulator with `JitStepper::with_requests(&design, &request_ids)` to evaluate
   only the selected output dependencies here.
3. Drive the response, call `settle`, then recheck the request and sample the outputs.
   Settle calls leave registers, RAM and assertion history unchanged. Apply external
   device effects once per accepted transaction in the host.
4. Call `commit` once for the rising edge. It updates storage even on assertion failure.
   Check `failure()` for the earliest failing edge (one-based) and assertion ID.
   Settle again to observe post-edge outputs.

Use `read_word` and `drive_word` for wider ports, with limb zero holding the low 64 bits.
Each drive or commit invalidates the previous observation. A reduced request settle
allows only the selected reads and requires a full settle before commit. Pausing the
loop preserves state. `restart` restores the initial image and clears the edge count
and failure history. `code_bytes` reports the total size of generated code buffers.

## Running the CPU reference model

Create a `Simulator::new(&design)` for four-state execution, drive the top inputs, then call
`eval_comb()` to settle that group of drives. Use `tick("clk")` for a pulse or `step_clocks`
for simultaneous rising and falling events. A cycle counts a group containing a rising edge.
Read a signal by ID, use `read_named` for a physical top port name, or inspect storage with
`memory`. `Simulator::with_mode(&design, StateMode::TwoState)` initializes storage to zero and
maps `X` and `Z` expression results to zero.

Use `Simulator::register_extern` with an instance ID and an `ExternModel` for each external
instance before evaluation. Models receive their named inputs on input changes and return all
output values. An unregistered instance produces a runtime error naming its Syl path. A failed
clocked assertion aborts the edge before sequential writes commit. Set `strict_unique` to turn
a unique-overlap diagnostic into an error. Set `fail_on_unknown_assertion` to reject an
unknown assertion reset or an unknown enabled condition at a sampling edge. Load a `readmemh`
overlay into one trajectory with `Simulator::load_memory_hex`. An invalid image leaves memory
unchanged.

## Simulation plans and protocol checks

The public `bench` module runs bounded, deterministic, four-state test plans against concrete
designs. `TestPlan::parse` accepts schema version 1 JSON up to `MAX_PLAN_BYTES` (4 MiB) and
65,536 steps. It rejects unknown fields, duplicate names, positional records, unsupported
schema versions, empty `top` and empty `steps` with `PlanError` and produces no test verdict.
`TestPlan::design` specializes a unique matching module via `SimDesign::from_hwir`, or callers
can pass an existing `SimDesign` to `TestPlan::compile`. Compilation binds ports and clocks to
dense IDs and rejects invalid names, widths, conflicting drivers and external instances. The
schedule may contain up to 1,000,000 ticks across all `repeat` iterations and full timeouts.
This is independent of the specialization budget.

Each tick applies drives together, settles combinational logic, samples handshakes, pulses all
due clocks as a group at `phase + n * period` from tick zero, then evaluates waits and output
expectations. Configured resets assert for their first `ticks` ticks according to port
polarity. All non-clock inputs require a driver at tick zero using fitting unsigned integers,
booleans for one bit, or exact-width `01xz` strings. Each step applies `drive` once and draws
`random` values from inclusive `min` and `max` bounds on every tick, or once per repeat when
`hold` is `true`. Step duration uses fixed `ticks` (default one), `wait` for an `until` map,
or `handshake` on one `clock` with one-bit `valid` and `ready`. Variable-duration steps
require a positive `timeout` measured in ticks, including ticks with no clock pulse. Each
`repeat` iteration checks `expect` on completion.

Protocol checks enforce strict sampling and reset rules. A scheduled synchronous reset must
reach each associated clock, and a handshake or clocked scoreboard cannot transfer while its
domain resets. Explicit expectations and monitors can still check reset behavior. Monitors,
ordered scoreboards and coverage bins with a `clock` sample before that clock's rising edge,
while unclocked observers sample settled outputs after every tick using an exact `when`
conjunction. A monitor must trigger without violating its check, a scoreboard must drain in
exact order with no extra or mismatched values, and coverage bins require `min_hits` (default
one, with zero informational).

Each call to `TestBench::run` starts an independent simulator. Use `RunOptions` to override
the seed or capture a concrete replay. Enabling `minimize` attempts bounded step deletion for
a concrete mismatch or assertion while preserving the original verdict. Runs return a
deterministic `TestReport` with `TestFailure` (distinguishing pre-edge and post-pulse
`phase`), `ScoreboardReport`, `CoverageReport`, optional `ReplayReport` (`pass`, `mismatch`,
`assertion` or `plan_only`) and portable `StimulusStep` vectors compatible with
`sylc sim --stimulus`. See [skid_test.json](../../examples/verification/skid_test.json) for a
schema version 1 `SkidBuffer` plan (`T_WIDTH` set to `8`, `seed` `42`) using `drive`,
`expect`, `repeat`, `random`, `handshake`, `wait`, monitors, scoreboards and coverage.

`TestBench::run_with_failure_vcd` captures a replay and writes a waveform through the failing
sample only on failure. Replay capture, minimization and failure VCDs check a 64 MiB
worst-case capture budget. A `plan_only` failure depends on plan observers or scheduling and
requires the original plan to reproduce the verdict. The exported drive sequence alone can
still be used with the simulator.

## Four-state VCD waveforms and diff

`VcdWriter::new` and `VcdWriter::filtered` write hierarchical four-state VCD at `1ns`
timescale. The filter predicate receives each `SignalId` and full Syl path without allocating
storage for excluded nets. `vcd::write_source_digest` appends optional versioned `$comment`
metadata (`syl.trace.source` with a positive version and 64-character lowercase SHA-256)
before writer creation and rejects invalid inputs. `VcdWriter::sample(time, &sim)` records
changes at the supplied nanosecond timestamp and returns an error if time moves backwards.
`VcdWriter::finish` flushes and returns the underlying writer.

Use `vcd::VcdReader::new` with a buffered input. Inspect `signals()` for the mapping from
paths to `VcdSignal` declarations and their `VcdId` values. Use `select` and
`VcdStream::next_tick` for streaming `VcdTick` values, or `index` to build a `VcdIndex` for
repeated `changes` and `value_at` queries.

`VcdReader::compare` diffs two readers in one pass under `vcd::compare::Options`, keeping `X`
and `Z` distinct and validating both streams through EOF before returning equality or a
difference. Empty `signals` selects every declaration by exact path in both recordings, and
explicit `vcd::compare::Signal` entries map logical `path` names to scope-qualified `left` and
`right` paths that may alias. `Options` also sets `context` (`0` through `64` samples on each
side of a mismatch, default `2`), `max_value_bytes` (default `DEFAULT_VALUE_BYTES`, 64 MiB)
and `Alignment` across `Time` (raw ticks for equal or mutually absent timescales, exact
integral femtoseconds for differing known timescales), `Tick` (raw tick numbers), `Rising`
(`0` to `1` clock transitions) and `Falling` (`1` to `0` clock transitions).

A `Comparison` covers at least one paired sample. Read `coverage.unit`, `coverage.samples`,
`coverage.left` and `coverage.right` for the alignment unit, paired sample count and terminal
positions. Use `coverage.complete()` to check for an unpaired tail. The fields `left_range`
and `right_range` give the inclusive tick ranges. The fields `left_tick` and `right_tick` and
the `signals()` iterator describe the first mismatch or the last paired sample. A `Mismatch`
records the lexically first differing `path`, the `sample` and its chronological `context`.

Expected failures return `vcd::compare::Error` for `Left` and `Right` stream errors,
`MissingTimescale`, `DifferentStarts`, `SignalLimit`, `ComparisonLimit`, `Incomplete` (equal
prefix with an unpaired tail) and `Invalid` (including unknown clock paths). An earlier value
difference before an unpaired tail still returns `Comparison` with `mismatch` populated and
incomplete coverage.

## Running independent trajectories

`BatchCpuSimulator` accepts `Value` inputs for independent trajectories. Signals are stored in
slot-major order. Each lane has its own RAM and event history. Lanes settle combinational
logic and sample clock groups independently. `new` selects two-state mode and `with_mode` also
supports four-state values. A clocked assertion failure carries the global lane index and the
one-based failing edge in both the batch error and its nested assertion diagnostic.

Compile a `FastProgram` from the specialized `SimDesign` and use it to create a
`FastBatchCpuSimulator`. Its `for_each_tile` callback receives a global lane offset and
exclusive access to a `FastTile`. Use the same program throughout. Fill each input limb with
`input_word`, masking unused high bits. Call `tick` for a rising edge followed by a low
settle, then read output limbs with `word`. `eval_comb` settles input changes without
advancing the clock. Each row holds one little-endian 64-bit limb across all trajectories in
the tile.

The fast path runs in two-state mode, initializes storage to zero and projects `X`/`Z` values
to zero. It supports a single external clock, synchronous resets, register updates, RAM words
up to 64 bits, fixed packed slices and clocked assertions. Wider packed buses use multiple
limbs. Compilation returns an error for unsupported operations such as wide division, dynamic
packed indexing or external cells. Wide addition, multiplication, bitwise logic and
equality use little-endian limbs. Products retain the low bits at the expression width after
operand extension. For two zero-extended 64-bit operands, the JIT can compute either half
of the 128-bit product independently. On an assertion failure, `tick` returns the tile-local
lane and one-based edge before committing the sequential updates. Add the tile offset to
recover the global trajectory index.

## Single trajectories

For deterministic two-state runs, `JitProgram` compiles the input generator, combinational
DAG, edge schedule and cycle loop with Cranelift. A compiled program can run independent
trajectories concurrently. Its reusable `JitCpuSimulator` workspace starts each trajectory at
zero. Registers cross native loop iterations as SSA block arguments. RAM stays in
word-addressed storage. The final low-phase settle returns all output limbs, including at
cycle zero.

`FastTile` uses the scalar interpreter for a single lane in two-state mode. Continuous ticks
settle once before sampling the edge. A read after the edge materializes the low-phase values
and subsequent reads share that settlement. `FastFamilyProgram` uses SIMD rows for independent
sibling subtrees with matching concrete programs. Scalar boundary operations pack and unpack
parent pins, and parent and member storage sample the same old state.

## Routed batches

`select_backend` uses the explicit GPU availability and cache-hit observations in
`BackendRequest`. `select_local_backend` obtains those observations on the host and retains
the selected program for repeated calls to `LocalBackend::run`. Its `selection.backend` names
the actual engine. The static `selection.reason` explains the routing decision.
When acceleration fails, `LocalBackend::fallback_error()` gives the underlying error.
Automatic batch routing in `sylc sim` reports these details. `run_batch` executes an
explicitly resolved backend. `BatchOptions` defaults to two-state execution. The reference
backend also accepts four-state execution. Setting `fail_on_x` requires four-state checks on
sampled assertions and settled outputs. Accelerated backends require two-state mode and
exclude `strict_unique` and `fail_on_x`.

Each lane uses the same SplitMix64 input stream on all backends. The first edge asserts top
resets according to polarity. Packed top ports occupy consecutive 64-bit word indices in
declaration order. `batch_stimulus_word` takes the port's first index and a little-endian limb
offset. The final digest is the wrapping sum of output words multiplied by
`2 * (output_limb * batch + lane) + 1`. At zero cycles each backend settles the initial inputs
and computes this digest. Assertion detection orders failures by global stimulus step, lane
and assertion ID, while execution continues through the requested final cycle. The run
verifies that coordinate with the reference simulator and returns its source location.
`replay_failure` can also record the reference waveform through the failing edge.

CUDA runners compile on demand with `nvcc`. The cache key covers generated source, compiler
version and target architecture. Forced family mode uses a single-thread block for a design
without independent mappable children.
