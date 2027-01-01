# `syltest` for Python

`syltest` brings cycle-accurate four-state Syl simulation and SMT-backed formal verification into standard Python test suites (`pytest` or `unittest`). The package requires Python 3.10 or newer, has zero runtime third-party Python dependencies, and communicates directly with a matching `sylc` compiler binary.

## Installation and Project Layout

From the root of the Syl checkout, build `sylc` and install the Python package into an active virtual environment:

```sh
cargo build --locked -p sylc
python -m pip install ./bindings/python
export SYLC="$PWD/target/debug/sylc"
```

`Design` locates the compiler through `sylc=` if passed explicitly, falls back to the `SYLC` environment variable, and otherwise searches `PATH`.

When you instantiate `Design(...)`, it records a base working directory in `design.cwd` (defaulting to Python's current working directory at construction time). All relative paths—including hardware sources, session recordings, solver output folders, counterexample witnesses, and VCD exports—resolve against `design.cwd`. The examples in this guide run relative to the Syl repository root. If your test project sets `cwd=` to point at a separate hardware repository, pass resolved absolute paths (such as `Path("artifacts").resolve() / "run.jsonl"`) whenever you want output artifacts written inside your test repository.

## Writing a Hardware Test

A `syltest` simulation test looks like ordinary Python code. It can drive top-level interfaces, inspect internal registers inside child modules without extra debug pins, and assert protocol behavior directly without scraping VCD waveforms:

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

You can call `test_two_writes()` directly or save it as `test_buffer.py` and run `pytest`. Each `with skid.sim() as dut:` block launches a dedicated reference simulator subprocess owned by the current thread and shuts it down cleanly when the block exits, even if an assertion raises an exception. Every new session starts in its raw four-state uninitialized state without an implicit reset. For a larger model-checking example, see the [seeded queue test](tests/test_sim.py), which validates 200 cycles of adaptive backpressure against a Python `collections.deque` reference model.

## Driving, Sampling, and Stepping a Design

When Syl elaborates a top-level `Stream` bundle, it expands the interface into physical ports such as `up_payload` and `down_valid` (available in `dut.ports["up_payload"]`). Interactive simulation accepts both physical port names and exact dotted source paths, so `dut["up_payload"]` and `dut.up.payload` address the same top-level input. Internal hierarchy signals such as `buffered.head` are always read-only.

### Driving Inputs and Reading Four-State Values

- **Driving pins (`poke`):** `dut.poke("up_payload", 17)`, `dut.up.payload.poke(17)`, and `dut.poke(up_payload=17)` all drive the same top-level input. Passing a dictionary or multiple keyword arguments drives an entire group of top inputs or inouts simultaneously. Clock pins advance exclusively via `step`, `reset`, or `transaction`.
- **Sampling four-state logic (`peek` and `Value`):** `dut.peek("buffered.head")` and `dut.buffered.head.peek()` return a `Value` object. Inspect `.bits` for its lowercase MSB-first four-state string, check `.is_known` to verify no `x` or `z` bits are present, convert unsigned values with `int(sample)`, or read two's-complement signed integers via `.signed`. Integer conversions and numeric comparisons raise `UnknownValue` if any bit is `x` or `z`. Comparing a `Value` against a bit-string literal (such as `sample == "10XZ"`) performs an exact-width, case-insensitive four-state check, whereas integer equality compares numeric values (`"0001"` equals `1`, not the single-bit string `"1"`).
- **Coherent multi-signal snapshots (`read`):** `dut.read("up_ready", "down_valid", "buffered.full")` samples several paths in a single request and returns a dictionary. Reading a signal on an untouched session settles combinational logic once; subsequent reads observe the current settled state without advancing simulation time.
- **Accepted literal encodings:** Drive and expect operations accept arbitrary-width unsigned integers, booleans, previously sampled `Value` instances, or case-insensitive `01xz` strings. Known literals narrower than the target signal are zero-extended automatically, literals containing `x` or `z` must match the exact signal width, and values wider than the signal are rejected.

### Clock Pulses, Resets, Expectations, and Diagnostics

- **Stepping and resetting:** `dut.step(5)` batches five rising/falling pulses of a single-clock design in one simulator round-trip, while `dut.step(clock=["a", "b"])` pulses multiple clock domains simultaneously as a single group. `dut.reset(2, clock="a", signal="rst_n")` asserts the reset signal using its declared active polarity, pulses the clock twice, and releases reset without an extra clock pulse. Specify `signal=` when a module declares multiple resets, and `clock=` when driving a synchronous reset across multiple clock domains.
- **Assertions and bounded waits:** `dut.expect("buffered.head", 17)` settles combinational logic and verifies the value immediately without pulsing a clock, whereas `dut.step(expect=...)` verifies expectations after pulsing the selected clock group. `dut.wait_until("down_payload", 34, timeout=8)` checks the current state and steps up to eight clock pulses until the match succeeds, returning the elapsed pulse count or raising `WaitTimeout`. Value-based `wait_until` automatically keeps waiting across unknown (`x`/`z`) samples.
- **Step counters and runtime diagnostics:** `dut.steps` counts all simulator transactions (including clock-free settles), whereas `dut.cycle` counts committed rising-edge clock groups. After any step, `dut.logs` and `dut.warnings` expose `$display`-style messages and nonfatal runtime warnings (such as overlapping `select unique` guards), paired with `dut.logs_truncated` and `dut.warnings_truncated` flags if output exceeded the engine's per-transaction budget. Pass `sim(strict_unique=True)` to promote `select unique` overlap warnings into immediate simulation failures.

When writing a custom predicate lambda for `wait_until` against a register that powers up unknown, guard integer comparisons with `.is_known` so unknown startup cycles continue waiting rather than raising `UnknownValue`:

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

### Hierarchy Discovery and Escaped Paths

Use subscript syntax (`dut[...]`) for hierarchy paths that collide with Python method names, contain generated scopes, or include `$local` identifiers. Port and signal discovery queries metadata lazily without settling or advancing the circuit:

```python
with skid.sim() as dut:
    print(dut.ports["up_payload"].width)
    for signal in dut.signals("buffered."):
        print(signal.kind, signal.path, signal.width, signal.source)
    print(dut["buffered.$local.valid"].info)
```

### Batched Transactions and Parameterized Designs

For high-throughput test loops, `dut.transaction(...)` fuses input drives, multi-cycle clock pulses, signal reads, and post-step expectations into a single protocol exchange. Each iteration applies `drive` atomically, settles combinational logic, and pulses `clocks` (omit `clocks` to perform a pure combinational settle). The final repetition produces the returned sample dictionary and checks `expect`, while hardware assertions inside the Syl design remain active on every intermediate clock edge. Configure the per-request wall-clock deadline in seconds via `sim(timeout=30)`:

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

To instantiate parameterized modules, pass `params={"T_WIDTH": 97}` to `Design(path, top="SkidBuffer", ...)` or load a pre-resolved instance configuration with `Design(path, instance="skid97.json")` (`top`/`params` and `instance` are mutually exclusive; if a standalone source file was relocated, the SDK confirms its canonical top path via `sylc inspect --instance` before accepting formal reports). `Design` also accepts project configuration options (`manifest`, `std_root`, `no_std`, and `resources`), while `sim(...)` and session replay share runtime verification options (`strict_unique`, `fail_on_x`, and `mem_init`).

## Asynchronous Resets

Calling `dut.reset(cycles=0)` executes an asynchronous reset sequence using two clock-free combinational settles: the first asserts reset at its declared active polarity alongside any inputs in `drive`, and the second deasserts reset while leaving those `drive` inputs held. Omit `clock=` even on multi-clock modules—passing a non-empty clock group with `cycles=0` raises `ValueError`. Because synchronous registers sample reset only on an active clock edge, always use one or more cycles for synchronous resets (`dut.step(0)` is invalid):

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

## Direct Memory Inspection

`dut.memory(path, addr)` and `dut.read_memory(path, start, count)` inspect RAM and FIFO storage directly without disturbing circuit state. Supply an exact full or top-relative memory path and a zero-based unsigned 32-bit word address, reading up to 256 consecutive words per request. Memory reads work immediately at cycle 0—even on uninitialized `x` contents when `fail_on_x=True`—and never settle combinational logic, pulse clocks, or increment `steps` and `cycle` (whereas the first signal `peek` still performs an initial settle):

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

## Recording and Replaying Portable Sessions

Passing `record="buffer.jsonl"` to `sim(...)` captures every simulator interaction in the portable JSON Lines v1 session format, resolving relative filenames under `design.cwd`. Always choose a fresh file path whose parent directory already exists; when saving recordings inside an external test repository, resolve an absolute path first (`record = Path("artifacts/run.jsonl").resolve(); record.parent.mkdir(parents=True, exist_ok=True)`).

Preflight validation errors (such as driving a nonexistent port) raise `SimulationError` with `terminal=False` and leave simulator state untouched. Expectation failures (`Mismatch`) and hardware assertion violations (`AssertionFailed`) subclass `AssertionError`, carry structured failure context, finalize the recording, and terminate the session:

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

Recordings created in Python replay identically in the Rust and Scala SDKs (and vice versa). When you call `design.replay_session(path)` on the matching `Design`, the client launches a fresh simulator and verifies the full handshake greeting (including source and memory digests), every recorded response, the final exchange count, clean EOF on stdout within the final request's timeout, and the process exit code (`0` for normal close, `1` for a terminal hardware/expectation failure). Any divergent observation, unexpected exit, trailing stdout data, or truncated log raises `ReplayError`. Verified runs return a `ReplayReport` containing `requests`, `steps`, `cycle`, and `failure` (`None` on clean sessions). Because the session log records protocol exchanges with `sylc`, host-side Python callbacks and `assert` statements execute when running the Python test itself.

## Formal Property Verification

Formal jobs require SymbiYosys (`sby`), Yosys with `yosys-smtbmc`, and an SMT solver on `PATH`. `sylc` defaults to `solver="yices"` (using `yices-smt2`); pass `solver="z3"` when running with Z3.

Unlike interactive simulation, formal expressions refer exclusively to physical top-level data ports via `port("...")` (for example, `port("down_payload")` rather than the interactive alias `dut.down.payload`). `sylc` type-checks all port names and bit widths against the elaborated top module. Properties sample signals immediately before each active rising clock edge after reset; calling `.past()` references the value from the preceding active edge and skips checking that property on the first active post-reset edge:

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

### Symbolic Expression Rules

- **Explicit bit widths:** Compare multi-bit ports against explicit `bits(value, width=...)` constants, such as `delayed == bits(17, width=8)`. Comparing a port against a bare Python `int` (`delayed == 17`) raises `TypeError`; omitting `width=` (`bits(17)`) encodes the minimum unsigned width (`5` bits for `17`). Single-bit signals also accept `True` and `False`.
- **Symbolic operators:** Combine expressions with `==`, `!=`, `&`, `|`, `~`, and `.implies(...)`, parenthesizing comparisons when combining them with `&` or `|` (Python's `and`, `or`, and `not` short-circuit to booleans and cannot build symbolic ASTs).
- **Scope rules:** `past()` supports one cycle of lookback. Assumptions and their `enable=` guards may reference only top-level inputs. Keep clocks, resets, and internal hierarchy out of host expressions; inline hardware assertions written inside the Syl RTL automatically participate in every formal job.

### Protocol Monitors, Verdicts, and Witness Replay

For modules using standard `Stream` interfaces, you can constrain upstream producers or cover downstream handshakes directly—for example, `skid.prove(assume_stream="up", **options)` or `skid.cover(stream="down", assume_stream="up", **options)`. Each `cover` invocation accepts exactly one target: a single `cover(...)` property, one `goal=` output port, or one `stream=` interface. `depth` counts total rising edges including synchronous `reset_cycles=`, `timeout=` sets the solver wall-clock limit in seconds, and relative paths in `out_dir=`, `stage.replay(...)`, `vcd=`, and `stimulus_out=` resolve under `design.cwd` (provide a fresh `out_dir=` to persist solver files or omit it to let `sylc` allocate one).

Always assert an exact outcome via `.expect(...)` or inspect `.status`. Formal runs return structured reports across all nine verdicts—`proved`, `bounded`, `covered`, `failed`, `unreached`, `unknown`, `timeout`, `missing_tool`, and `error`—exposing `.report`, `.diagnostics`, `.exit_code`, and `.out_dir` even when the solver exits nonzero:
- **Counterexample confirmation:** When an assertion fails, `sylc` replays the solver witness in its native four-state simulator. If native confirmation is `unavailable` (for instance, due to uninitialized state mismatch), `.counterexample` is omitted; once natively `reproduced`, `failed.counterexample` is populated and `failed.replay()` is enabled. You can also replay a saved witness directly with `stage.replay("counterexample.json", vcd="failure.vcd").expect("reproduced")`, which distinguishes `reproduced`, `invalid`, `mismatch`, and `error`.
- **Report integrity checks:** Compiler startup errors or missing report files raise `SylcError` with compiler diagnostics. Before returning any formal verdict, the SDK validates the echoed design identity, property definitions, assumptions, solver settings, and coverage goal against your request, raising `ProtocolError` if any field or bound differs.

## Running the Python SDK Test Suite

From the repository root with `SYLC` pointing at a matching compiler build, run the fast simulation test suite or enable `SYL_REQUIRE_FORMAL=1` to include live SymbiYosys/Z3 integration tests:

```sh
PYTHONPATH=bindings/python/src python -B -m unittest discover -s bindings/python/tests -p '*test*.py' -v
SYL_REQUIRE_FORMAL=1 PYTHONPATH=bindings/python/src python -B -m unittest discover -s bindings/python/tests -p '*test*.py' -v
```
