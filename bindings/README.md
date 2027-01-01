# Language Bindings (`syltest`)

`syltest` lets you verify Syl hardware designs from standard software test frameworks in Python, Rust, and Scala 3. Through a unified programming model, you can drive a live four-state reference simulator, inspect registers deep inside a module hierarchy without wiring out debug ports, record portable execution traces, and prove formal properties with SMT solvers.

All three SDKs communicate with `sylc` over the JSON Lines [verification protocol](../docs/verification-protocol.md). Because the compiler owns simulation semantics, hierarchy discovery, and formal harness generation, every language binding observes identical cycle-by-cycle behavior—and integrating an additional host language takes nothing more than spawning a child process and exchanging JSON Lines over standard I/O.

## Running the Binding Test Suites

From the repository root with Python 3.10+ and Rust 1.88+ on `PATH`, use the unified [test runner](../scripts/test_bindings.py) to build `sylc` once via Cargo and run any language suite directly against the local checkout:

| SDK | Test Command | Using the SDK in Your Own Project |
|---|---|---|
| [Python](python/README.md) | `python3 -B scripts/test_bindings.py --python` | Install `./bindings/python` with `pip` inside a virtual environment. |
| [Rust](rust/README.md) | `python3 -B scripts/test_bindings.py --rust` | Add `syltest` to `[dev-dependencies]` pointing at `bindings/rust`. |
| [Scala 3](scala/README.md) | `python3 -B scripts/test_bindings.py --scala` | Use JDK 17 and `sbt` with the Scala 3 project under `bindings/scala`. |

Simulation tests require a JVM only when running the Scala suite; Cargo and `sbt` fetch crate and library dependencies automatically on first run. To test against an existing matching `sylc` binary instead of compiling one with Cargo, pass `--sylc /path/to/sylc` or set the `SYLC` environment variable to its absolute path. With a prebuilt compiler, the Python SDK runs entirely on the Python standard library.

To include formal verification tests, append `--formal` and ensure `sby` (SymbiYosys), `yosys`, `yosys-smtbmc`, and `z3` are available on `PATH`. The repository's [verification workflow](../.github/workflows/verification.yml) pins a known-good Linux formal toolchain and selects Z3 explicitly in solver jobs; install `yices-smt2` as well if you use `sylc`'s default Yices solver configuration.

## Inspecting Internal State During Live Simulation

Hardware tests often need to confirm that internal pipeline stages or buffers enter specific microarchitectural states under backpressure. In [`examples/formal/checked_skid.syl`](../examples/formal/checked_skid.syl), the top-level `CheckedSkid` module wraps an eight-bit [skid buffer](../examples/std/skid.syl) inside a child instance named `buffered`. By stalling the downstream receiver (`down_ready=0`) and pushing `17` followed by `34`, a test can verify directly that `17` remains parked in `buffered.head` while the buffer marks itself full, then release backpressure and observe `34` emerge downstream—all without modifying the RTL to expose internal registers.

Run this end-to-end check from the repository root in a Unix shell:

```sh
cargo build --locked -p sylc
export SYLC="$PWD/target/debug/sylc"
export PYTHONPATH="$PWD/bindings/python/src"
python3 -B - <<'PY'
from syltest import Design

design = Design("examples/formal/checked_skid.syl", "CheckedSkid")
with design.sim() as dut:
    dut.poke(up_valid=0, up_payload=0, down_ready=0)
    dut.reset()
    for word in (17, 34):
        dut.up_ready.expect(1)
        dut.step(drive={"up_valid": 1, "up_payload": word})
    dut.buffered.head.expect(17)
    dut.buffered.full.expect(1)
    dut.step(drive={"up_valid": 0, "down_ready": 1})
    dut.down_payload.expect(34)
PY
```

Every `syltest` SDK exposes the same hierarchy traversal and assertion primitives on an active simulator session `dut`:

| Operation | Python | Rust | Scala 3 |
|---|---|---|---|
| Sample a child register | `dut.buffered.head.peek()` | `dut.peek("buffered.head")?` | `(dut / "buffered" / "head").peek()` |
| Assert an expected value | `dut.buffered.head.expect(17)` | `dut.expect("buffered.head", 17)?` | `(dut / "buffered" / "head").expect(17)` |

Simulation follows clear, deterministic cycle boundaries:
- **Top-level drives vs. internal reads:** Top-level inputs are writable via physical port names (or dotted source aliases in interactive sessions), whereas internal hierarchy paths such as `buffered.head` are strictly read-only. Use `peek` whenever test logic needs to inspect current values and decide what stimulus to apply next.
- **Pre-edge handshake sampling and post-edge observation:** Each `step` applies new input drives, settles combinational logic, pulses the active clock, and returns settled post-edge values. Sample combinational handshake flags (`valid` and `ready`) *before* stepping the clock to determine whether a transfer commits on that rising edge.
- **Four-state fidelity:** Uninitialized registers and memories preserve exact `x` and `z` logic states until reset or driven with known values.

## Proving the Same Invariant with an SMT Solver

Directed simulation verifies concrete input sequences; formal verification proves the invariant across *every* legal input sequence. Using the same shell environment with the formal toolchain on `PATH`, you can prove inductively that `CheckedSkid` holds `down_payload` steady whenever a downstream transfer stalls, subject to the upstream `Stream` handshake contract:

```sh
python3 -B - <<'PY'
from syltest import Design, check, port

design = Design("examples/formal/checked_skid.syl", "CheckedSkid")
stalled = port("down_valid") & ~port("down_ready")
data = port("down_payload")
keep = check("keep_head", data == data.past(), enable=stalled.past())
design.prove(keep, depth=8, assume_stream="up", solver="z3").expect("proved")
PY
```

Host formal expressions reference physical top-level ports and sample immediately before each active rising clock edge. Any property referencing `past()` begins evaluation on the second active rising edge after reset so that its previous sample is well-defined.

Formal runs distinguish exact verification outcomes:
- `proved` establishes inductive validity for unbounded cycle depths under the active assumptions.
- `bounded` confirms that no violation exists within the checked depth prefix.
- `covered` demonstrates a concrete trace reaching a target cover condition.
- `failed` reports a property or assertion violation; check the native replay status on the failure report to confirm the counterexample was reproduced in Syl's four-state simulator before replaying or exporting waveforms. See the individual SDK guides for complete counterexample replay workflows.

## Running the Full Verification Matrix

To run simulation and formal integration tests across Python, Rust, and Scala in a single pass:

```sh
python3 -B scripts/test_bindings.py --formal
```

`scripts/test_bindings.py` accepts any combination of `--python`, `--rust`, and `--scala`, defaulting to all three when none are specified. Setting `SYL_REQUIRE_FORMAL=1` enforces formal solver tests in CI, causing missing solver executables, skipped integration suites, or empty test selections to fail immediately. For Scala, the runner invokes [sbt 2.x `testFull`](https://www.scala-sbt.org/2.x/docs/en/reference/sbt.html) so changes to `sylc` or `.syl` hardware files always re-execute the test suite rather than reusing cached JVM test results.

Once `sylc` is built in `target/debug/sylc`, you can also verify cross-language recording portability directly:

```sh
python3 -IB tests/bindings/interop_test.py --sylc "$PWD/target/debug/sylc"
```

This interoperability suite records both passing and failing sessions in each SDK and replays every recording through the other two language clients.
