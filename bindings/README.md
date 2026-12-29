# Test Syl designs from your own language

Use `syltest` to control a live four-state simulator, inspect a register in a
submodule, or run a formal check. The SDKs share the compiler and the
[verification protocol](../docs/verification-protocol.md). You can write a test
in another language using just a child process and JSON Lines.

## Run one suite

Start in the repository root with Python 3.10+ and Rust 1.88+ on PATH. Pick
one row. The [runner](../scripts/test_bindings.py) builds the checkout's
`sylc` once with Cargo and runs the selected integration tests. It does not
require a globally installed SDK.

| SDK | Command | For use in your own project |
|---|---|---|
| [Python](python/README.md) | `python3 -B scripts/test_bindings.py --python` | Install `./bindings/python` with pip in a virtual environment. |
| [Rust](rust/README.md) | `python3 -B scripts/test_bindings.py --rust` | Add `syltest` as a dev dependency on the local `bindings/rust` crate. |
| [Scala](scala/README.md) | `python3 -B scripts/test_bindings.py --scala` | Use JDK 17 and sbt with the Scala 3 project under `bindings/scala`. |

For simulation alone, only the Scala suite needs the JVM. Cargo and sbt may
download dependencies on first use. To reuse a matching compiler, pass
`--sylc /path/to/sylc` or set `SYLC` to its absolute path. With a prebuilt
compiler the Python suite runs with just the standard library.

Add `--formal` for solver tests. Put `sby` (SymbiYosys), `yosys`,
`yosys-smtbmc` and `z3` on PATH. The
[verification workflow](../.github/workflows/verification.yml) pins a Linux
build of the tools. When writing a test, select Z3 explicitly for that setup
or install `yices-smt2` for Yices.

## Read a register while the design runs

The [sample design](../examples/formal/checked_skid.syl) places an eight-bit
[skid buffer](../examples/std/skid.syl) in the child instance `buffered`.
Pause the receiver and write 17 followed by 34. Check that 17 is still at the
head, then resume transfers. The register stays inside the design.

Try this from the repository root on a Unix shell with Cargo's default target
directory. It uses the Python source directly.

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

With a running session called `dut`, the same child register can be checked
from all three languages.

| Test operation | Python | Rust | Scala |
|---|---|---|---|
| Read the value | `dut.buffered.head.peek()` | `dut.peek("buffered.head")?` | `(dut / "buffered" / "head").peek()` |
| Check the first word | `dut.buffered.head.expect(17)` | `dut.expect("buffered.head", 17)?` | `(dut / "buffered" / "head").expect(17)` |

Use `peek` to decide what to do next. An internal path such as
`buffered.head` is read-only. Drive top inputs by physical port name. A
`step` applies drives, settles the design, pulses the clock and returns
settled outputs. Sample `valid` and `ready` before the edge to determine
whether the transfer will take place. Keep `x` and `z` as logic values until
the signal is known.

## Check the same behavior with a solver

With the same exports and the formal tools on PATH, ask whether the receiver's
payload stays unchanged after a stalled transfer. The solver chooses the input
sequence subject to the upstream Stream contract.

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

Formal expressions use top ports and sample at active rising edges. A
property with `past` starts on the second active edge after reset. A `proved`
result establishes the property by induction under the recorded assumptions.
A `bounded` result covers only the checked prefix. A `covered` result means a
goal was reached. For a failure, inspect the native replay status before
reusing a counterexample. See the SDK guides above for replay examples.

## Run all checks

```sh
python3 -B scripts/test_bindings.py --formal
```

The runner accepts multiple language flags and defaults to all three.
`SYL_REQUIRE_FORMAL=1` enables solver tests in CI. Missing tools, skipped
integration tests and empty suites fail the check. The Scala runner uses
[sbt 2.x `testFull`](https://www.scala-sbt.org/2.x/docs/en/reference/sbt.html)
so a change to `sylc` alone still exercises the tests.

After the default build, run `python3 -IB tests/bindings/interop_test.py --sylc "$PWD/target/debug/sylc"` to replay each SDK's passing and failing sessions in both other languages.
