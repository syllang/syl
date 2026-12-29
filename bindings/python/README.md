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
use source paths relative to the repository root. Set `cwd=Path(...)` to change the working
directory for the design, output files and subsequent replays.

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

- `dut.poke("up_payload", 17)`, `dut.up.payload.poke(17)` and `dut.poke(up_payload=17)`
  drive the same top input. A mapping or keyword arguments drive a group simultaneously.
  Only top inputs and inouts accept drives. Clock edges use `step`.
- `dut.peek("buffered.head")` and `dut.buffered.head.peek()` return a `Value`. Read its exact
  MSB-first `.bits` string, check `.is_known`, call `int(sample)` for an unsigned value, or use
  `.signed` for two's complement. Conversions and integer comparisons raise `UnknownValue` on
  X or Z. Use `.bits` or `expect` to test these states literally.
- `dut.read("up_ready", "down_valid", "buffered.full")` returns one coherent dictionary
  snapshot. The first read on an untouched session settles the design once. All subsequent
  reads observe the last stable sample without advancing time.
- `dut.step(5)` sends one transaction that pulses the only clock five times.
  `dut.step(clock=["a", "b"])` pulses two domains as a simultaneous group.
  `dut.reset(2, clock="a", signal="rst_n")` asserts the selected reset according to its
  declared polarity, clocks twice and releases without an extra pulse. Multiple clocks or
  resets require an explicit choice.
- `dut.expect("buffered.head", 17)` settles and checks without a pulse. `dut.step(expect=...)`
  checks after the chosen pulse group. `wait_until("down_valid", 1, timeout=8)` checks now
  and after each pulse, returning the number of pulses or raising `WaitTimeout`. You can also
  pass a callable such as `dut.wait_until(lambda d: d.peek("down_payload") == 34)`.
- `dut.steps` counts simulator steps including clock-free settles. `dut.cycle` counts committed
  rising-edge groups. `dut.logs` holds messages from the last step transaction. Check
  `dut.logs_truncated` when a step or repeat generated more than the engine's log budget.
  `dut.warnings` and `dut.warnings_truncated` similarly report nonfatal diagnostics, such as
  overlapping `select unique` guards. Use `sim(strict_unique=True)` to stop at the first overlap.
- Drive and expect unsigned integers of arbitrary width, booleans, sampled values or
  strings containing `01xz`. The simulator extends known shorter values with zeros. X/Z
  values require the full signal width. A value too wide for its signal is rejected.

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
`manifest`, `std_root`, `no_std` and `resources` select project inputs. Simulation also accepts
`strict_unique`, `fail_on_x` and `mem_init`. Use the same flags for replay.

## Inspect a FIFO's storage

Memory access is read-only. Use an exact full or top-relative path and a zero-based word
address. Read up to 256 consecutive words at a time. The first read on an untouched session
settles once. Repeated reads never pulse a clock or modify the contents.

```python
from syltest import Design

fifo = Design("examples/std/fifo.syl", "SyncFifo", params={"T_WIDTH": 8, "DEPTH": 4})
with fifo.sim() as dut:
    dut.reset()
    dut.step(drive={"push": 1, "pop": 0, "wdata": 17})
    assert dut.memory("storage", 0) == 17
    words = dut.read_memory("storage", 0, 4)
    assert [word.bits for word in words] == ["00010001", "xxxxxxxx", "xxxxxxxx", "xxxxxxxx"]
```

## Record once, check again

Opt in with a new file. This example deliberately gets the first byte wrong. `Mismatch`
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

## Write and prove a property

Install SymbiYosys, Yosys with `yosys-smtbmc`, and either Yices (default) or Z3 on PATH.
The following jobs use Z3. The compiler checks property widths against the same selected
top. Formal checks sample just before each active rising edge after reset. `past()` refers to
the previous active sample and skips the first active edge for that property.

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

Use physical top data ports and exact-width `bits` constants. Combine expressions with
`==`, `!=`, `&`, `|`, `~` and `.implies(...)`. Parenthesize comparisons. Python boolean operators
cannot build symbolic expressions. One layer of `past()` is supported. Assumptions and their
enables are limited to inputs. Keep clocks, resets and internal hierarchy out of host
expressions. Assertions written in Syl remain part of the job.

For an existing protocol monitor you can run `skid.prove(assume_stream="up", **options)`
or `skid.cover(stream="down", assume_stream="up", **options)`. Select one cover property,
one `goal=` output, or one `stream=`. Depth includes reset edges. Choose a fresh
`out_dir=` for persistent solver artifacts, or let Syl create one. The command's `timeout=`
is in seconds. `reset_cycles=` controls the synchronous reset prefix where applicable.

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
