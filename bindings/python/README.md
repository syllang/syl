# syltest for Python

Write ordinary Python tests against a live Syl design and run formal checks on the same
selection. Python 3.10 or newer is required. The package has no runtime Python dependencies.
Use a matching `sylc` executable. Build and install from the root of this checkout in a virtual
environment.

```sh
cargo build --locked -p sylc
python -m pip install ./bindings/python
export SYLC="$PWD/target/debug/sylc"
```

Leave `SYLC` unset to find `sylc` on PATH, or pass `sylc=` to `Design`. The following examples
use source paths relative to the repository root. `Design` keeps its working directory in
`design.cwd`, defaulting to the Python working directory when you construct the design.
Relative paths for sources, recordings, solver output, witnesses and VCDs all use that
directory. If you set `cwd=` to a separate hardware checkout, pass absolute paths such as
`Path("artifacts").resolve() / "run.jsonl"` to keep output in your test project.

## Check a two-entry buffer under backpressure

This example is a complete Python test. It reads registers in a child instance, checks the
interface contract and waits for the buffer to drain. No debug ports or waveform files are
needed.

```python
from syltest import Design

skid = Design("examples/formal/checked_skid.syl", top="CheckedSkid")

def test_two_writes():
    with skid.sim() as dut:
        dut.reset(drive={"up.valid": 0, "up.payload": 0, "down.ready": 0})
        dut.step(drive={"up.valid": 1, "up.payload": 17})
        dut.up.payload.poke(34)
        dut.buffered.full.expect(0)
        dut.step()
        dut.buffered.full.expect(1)
        dut.buffered.head.expect(17)
        dut.buffered.tail.expect(34)

        dut.poke(up_valid=False, down_ready=True)
        dut.down.payload.expect(17)
        dut.step()
        dut.down.payload.expect(34)
        dut.down.valid.wait_until(0, timeout=1)
```

Call `test_two_writes()` directly, or save it as `test_buffer.py` for pytest. Each `with` opens an
independent reference simulator process for the chosen design. Use the session on its owning
thread. An exception leaves no simulator running. A new session starts with uninitialized
state and no implicit reset. The [seeded queue test](tests/test_sim.py) uses a standard-library
`deque` to check 200 adaptive cycles against an independent model.

## Sample a design

Syl expands a top-level Stream into physical ports such as `up_payload` and `down_valid`.
Look up widths with `dut.ports["up_payload"]`. Interactive reads and writes also accept
exact dotted source paths, so `dut.up.payload` and `dut["up_payload"]` refer to the same
input. Internal paths such as `buffered.head` are read-only.

- `dut.poke("up_payload", 17)`, `dut.up.payload.poke(17)` and `dut.poke(up_payload=17)`
  drive the same top input. A mapping or keyword arguments drive a group simultaneously.
  Only top inputs and inouts accept drives. Clock edges use `step`.
- `dut.peek("buffered.head")` and `dut.buffered.head.peek()` return a `Value`. Read its exact
  MSB-first `.bits` string, check `.is_known`, call `int(sample)` for an unsigned value, or use
  `.signed` for two's complement. Conversions and integer comparisons raise `UnknownValue` on
  X or Z. For a literal comparison, `sample == "10XZ"` requires four bits and accepts either
  case for X and Z. The `.bits` string is always lowercase. A known sample with bits `"0001"`
  equals the integer `1` and differs from the one-character string `"1"`.
- `dut.read("up_ready", "down_valid", "buffered.full")` returns one coherent dictionary
  snapshot. The first signal read on an untouched session settles the design once.
  Subsequent reads observe the last stable sample without advancing time.
- `dut.step(5)` sends one transaction that pulses the only clock five times.
  `dut.step(clock=["a", "b"])` pulses two domains as a simultaneous group.
  `dut.reset(2, clock="a", signal="rst_n")` asserts the selected reset according to its
  declared polarity, clocks twice and releases without an extra pulse. Select a reset with
  `signal=` if several are available. For clocked resets, select `clock=` if several exist.
- `dut.expect("buffered.head", 17)` settles and checks without a pulse. `dut.step(expect=...)`
  checks after the chosen pulse group. `dut.wait_until("down_payload", 34, timeout=8)`
  checks now and after each pulse, returning the pulse count or raising `WaitTimeout`.
  This form keeps waiting through unknown samples. A predicate comparing a sample with
  an integer should first check `.is_known` to avoid `UnknownValue`.
- `dut.steps` counts simulator steps including clock-free settles. `dut.cycle` counts committed
  rising-edge groups. `dut.logs` holds messages from the last step transaction. Check
  `dut.logs_truncated` when a step or repeat generated more than the engine's log budget.
  `dut.warnings` and `dut.warnings_truncated` similarly report nonfatal diagnostics, such as
  overlapping `select unique` guards. Use `sim(strict_unique=True)` to stop at the first overlap.
- Drive and expect unsigned integers of arbitrary width, booleans, sampled values or
  strings containing `01xz` in either case. The simulator extends known shorter values with
  zeros. X/Z values require the full signal width. A value too wide for its signal is rejected.

To wait for a register that starts unknown, guard the sample in the predicate. Here the
first reset edge makes the payload known. The next edge accepts a new payload.

```python
with skid.sim() as dut:
    dut.poke(rst=1, up_valid=0, up_payload=0, down_ready=0)
    assert not dut.down.payload.peek().is_known
    dut.wait_until(
        lambda d: (word := d.down.payload.peek()).is_known and word == 0,
        timeout=1,
    )
    dut.poke(rst=0, up_valid=1, up_payload=34)
    dut.wait_until("down_payload", 34, timeout=1)
```

Use brackets for paths that collide with Python methods, contain generated components or
include `$local`. Signal discovery is lazy and only reads metadata.

```python
with skid.sim() as dut:
    print(dut.ports["up_payload"].width)
    for signal in dut.signals("buffered."):
        print(signal.kind, signal.path, signal.width, signal.source)
    print(dut["buffered.$local.valid"].info)
```

For high-throughput loops combine input, clock, read and check in one request. Each repetition
applies the drives together, settles, and pulses all selected clocks. Omit `clocks` to settle
a combinational design. The final repetition produces the returned sample and checks
expectations. In-design assertions can fail earlier. Each request has its own wall-clock
deadline, set with `sim(timeout=30)` in seconds.

```python
with skid.sim() as dut:
    dut.reset()
    sample = dut.transaction(
        drive={"up_valid": 1, "up_payload": 17, "down_ready": 0},
        clocks=["clk"], repeat=2,
        read=["buffered.head", "buffered.tail"],
        expect={"buffered.full": 1},
    )
    assert int(sample["buffered.head"]) == 17
```

Pass parameter bindings as `Design(path, top="SkidBuffer", params={"T_WIDTH": 97})` or load a
saved choice with `Design(path, instance="skid97.json")`. These options are mutually exclusive.
If moving a single source file changes the top's canonical path, the SDK asks
`sylc inspect --instance` to confirm that path before accepting a formal report.
`manifest`, `std_root`, `no_std` and `resources` select project inputs. Simulation also accepts
`strict_unique`, `fail_on_x` and `mem_init`. Use the same flags for replay.

## Assert and release an asynchronous reset

Use `dut.reset(cycles=0)` for two clock-free settles. The first asserts the reset at its
declared polarity and applies any other inputs in `drive`. The second releases the reset
and leaves those inputs in place. Omit `clock=` even on a multi-clock design. Passing a
nonempty clock group raises `ValueError`. Synchronous registers need a clock edge to
sample reset, so use one or more cycles for them. `dut.step(0)` remains invalid.

```python
from syltest import Design

sync = Design("examples/std/cdc.syl", top="Sync2FFAsyncLow")
with sync.sim() as dut:
    dut.reset(cycles=0, drive={"async_in": 1})
    assert (dut.steps, dut.cycle) == (2, 0)
    assert dut.dst_rst_n.peek() == 1
    assert dut.sync_out.peek() == 0
    dut.step(expect={"stage1": 1, "sync_out": 0})
    dut.step(expect={"sync_out": 1})
```

## Inspect a FIFO's storage

Memory reads use an exact full or top-relative path and a zero-based, unsigned 32-bit word
address. Read up to 256 consecutive words at a time. You can inspect initialized data or
unknown words before reset, even with `fail_on_x=True`. A memory read never settles the
design, pulses a clock or changes memory. The first signal `peek` still settles once.

```python
from syltest import Design

fifo = Design("examples/std/fifo.syl", "SyncFifo", params={"T_WIDTH": 8, "DEPTH": 4})
with fifo.sim() as dut:
    assert dut.memory("storage", 0) == "xxxxxxxx"
    assert (dut.steps, dut.cycle) == (0, 0)
    dut.reset()
    dut.step(drive={"push": 1, "pop": 0, "wdata": 17})
    assert dut.memory("storage", 0) == 17
    words = dut.read_memory("storage", 0, 4)
    assert [word.bits for word in words] == ["00010001", "xxxxxxxx", "xxxxxxxx", "xxxxxxxx"]
```

## Record once, check again

Recording and replay both resolve relative paths under `design.cwd`. Choose a new file
and create its parent directory first. For a recording in a separate test project, set
`record = Path("artifacts/run.jsonl").resolve()`, call
`record.parent.mkdir(parents=True, exist_ok=True)`, then pass `record` to both calls.

This example deliberately gets the first byte wrong. `Mismatch`
and `AssertionFailed` are assertion errors and preserve simulation context. After a terminal
failure use a new session. A preflight rejection is a `SimulationError` with `terminal=False`
and leaves state unchanged.

```python
from syltest import Mismatch

try:
    with skid.sim(record="buffer.jsonl") as dut:
        dut.reset()
        dut.step(drive={"up_valid": 1, "up_payload": 17, "down_ready": 0})
        dut.buffered.head.expect(34)
except Mismatch as error:
    print(error.path, error.phase, error.expected, error.actual, error.location)
else:
    raise AssertionError("expected a deliberate mismatch")

replayed = skid.replay_session("buffer.jsonl")
assert replayed.failure["code"] == "mismatch"
```

The JSON Lines v1 recording also works with the Rust and Scala clients. Select the design
explicitly before replaying any recording. The client checks the complete greeting including
source and memory digests, every recorded response and the final count. A successful
verification returns `ReplayReport` with `requests`, `steps`, `cycle` and the recorded `failure`
(or `None`). A different observation or incomplete record raises `ReplayError`. The log captures
interactions with Syl, so host-side Python assertions and callbacks must be run separately.
The simulator must finish within the final request's timeout, without extra stdout bytes.
The client requires exit status 0 for a clean close and 1 for a terminal design failure.
An unexpected exit, extra output or a timeout leaves the recording incomplete.

## Write and prove a property

Install SymbiYosys, Yosys with `yosys-smtbmc`, and a solver on PATH. The default
`solver="yices"` requires the `yices-smt2` executable. If you installed only Z3, pass
`solver="z3"` to each job as shown below.

Use physical data port names with `port()`. For example, the interactive
`dut.down.payload` on CheckedSkid corresponds to `dut.ports["down_payload"]` and
`port("down_payload")`. Formal expressions have no dotted source aliases.

The compiler checks widths against the selected top. Formal checks sample just before
each active rising edge after reset. `past()` refers to the previous active sample and
skips the first active edge for that property.

```python
from syltest import Design, assume, bits, check, cover, port

stage = Design("examples/std/pipeline.syl", top="DelayStage", params={"T_WIDTH": 8})
payload = port("payload")
delayed = port("delayed")
stall = port("stall")
captures = check("capture", delayed == payload.past(), enable=~stall.past())
options = {"depth": 8, "solver": "z3"}

stage.prove(captures, **options).expect("proved")
stage.bmc(captures, **options).expect("bounded")
stage.cover(
    assume("flow", ~stall),
    cover("reach17", delayed == bits(17, width=8)),
    **options,
).expect("covered")

failed = stage.bmc(check("wrong", delayed == payload), **options).expect("failed")
print(failed.failure, failed.out_dir)
failed.replay().expect("reproduced")
```

For integer comparisons in formal expressions, write `delayed == bits(17, width=8)`.
A bare integer such as `delayed == 17` raises `TypeError`. Explicit `bits(17)` uses the
minimum width of five bits. One-bit comparisons also accept `True` and `False`. Simulation
still accepts integers directly, for example `dut.down.payload.expect(17)`.

Combine expressions with `==`, `!=`, `&`, `|`, `~` and `.implies(...)`. Parenthesize comparisons.
Python boolean operators cannot build symbolic expressions. One layer of `past()` is supported. Assumptions and their
enables are limited to inputs. Keep clocks, resets and internal hierarchy out of host
expressions. Assertions written in Syl remain part of the job.

For an existing protocol monitor you can run `skid.prove(assume_stream="up", **options)`
or `skid.cover(stream="down", assume_stream="up", **options)`. Select one cover property,
one `goal=` output, or one `stream=`. Depth includes reset edges. Choose a fresh
`out_dir=` for persistent solver artifacts, or let Syl create one. The command's `timeout=`
is in seconds. `reset_cycles=` controls the synchronous reset prefix where applicable.
Relative paths in `out_dir=`, `stage.replay(...)`, `vcd=` and `stimulus_out=` use `stage.cwd`.

Always check an exact `.status` or call `.expect(...)`. Formal jobs preserve the nine verdicts
`proved`, `bounded`, `covered`, `failed`, `unreached`, `unknown`, `timeout`, `missing_tool` and
`error`, including structured reports on nonzero exit. `.report`, `.diagnostics`, `.exit_code`
and `.out_dir` provide the corresponding evidence. A failed assertion can have native replay
status `unavailable`. Only a reproduced failure supplies `.counterexample` and supports
`failed.replay()`. To rerun a saved counterexample, call
`stage.replay("counterexample.json", vcd="failure.vcd").expect("reproduced")`.
Replay outcomes also include `invalid`, `mismatch` and `error`. Startup errors or a missing
report raise `SylcError` with the compiler diagnostics. The SDK checks the reported design,
properties, assumptions, solver settings and goal against the request. A missing property
document or a different bound raises `ProtocolError` even if the tool printed `proved`.

## Run this package's tests

From the repository root with a matching `SYLC`, run either the simulator suite or the
complete suite including real SBY/Z3 jobs.

```sh
PYTHONPATH=bindings/python/src python -B -m unittest discover -s bindings/python/tests -p '*test*.py' -v
SYL_REQUIRE_FORMAL=1 PYTHONPATH=bindings/python/src python -B -m unittest discover -s bindings/python/tests -p '*test*.py' -v
```
