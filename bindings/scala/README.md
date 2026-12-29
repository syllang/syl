# Test a Syl design from Scala 3

Use `syltest` to drive inputs, inspect a child register, or compare a real
device under test with a Scala model. Each `sim` block owns a fresh
four-state simulator. The [formal guide](FORMAL.md) shows how to check
properties with Z3 and replay a solver counterexample.

## Run an example

Start in the Syl repository root with JDK 17, sbt and Cargo. The project
pins Scala 3.3.4 and sbt 2.0.8. Choose new filenames for the recordings.

```sh
export SYL_ROOT="$PWD"
cargo build --locked -p sylc
export SYLC="$SYL_ROOT/target/debug/sylc"
cd bindings/scala
sbt -batch 'runMain syltest.SessionExample record skid.jsonl'
sbt -batch 'runMain syltest.SessionExample verify skid.jsonl'
sbt -batch 'runMain syltest.SessionExample record-failure mismatch.jsonl'
sbt -batch 'runMain syltest.SessionExample verify mismatch.jsonl'
```

The [example](src/main/scala/syltest/SessionExample.scala) stalls a receiver
and sends two bytes. The first command prints `head=00010001 tail=00100010`.
The deliberate failure expects a clear full flag while both slots are
occupied. Verification reports the same mismatch on cycle 3.

For this repository's test suites, run `python3 -B scripts/test_bindings.py --scala`
from the root. Add `--formal` with the [solver tools](FORMAL.md) on PATH.
Alternatively, from `bindings/scala` with `SYLC` set, run `sbt -batch testFull`.
The process tests use a POSIX shell.

## Add the SDK to your own test project

Keep `SYL_ROOT` and `SYLC` from the first example. In a separate sbt
project, put the following in `build.sbt`. The dependency points at the
checkout so the test library and compiler can be upgraded together.

```scala
scalaVersion := "3.3.4"
lazy val sdk = RootProject(file(sys.env("SYL_ROOT") + "/bindings/scala"))
lazy val root = project.in(file(".")).dependsOn(sdk)
```

Use `sbt -batch testFull` to rerun all tests after changing only a Syl source
or the compiler. The default sbt 2 test task can reuse cached results.

Save the next example in `src/main/scala/BufferTest.scala` and run
`sbt -batch 'runMain BufferTest'`. The upstream producer waits for a free
slot before offering each byte. The test checks the internal head and
tail, lets the receiver consume a byte, then checks the public output.

```scala
import java.nio.file.Path
import syltest.*

object BufferTest:
  def main(args: Array[String]): Unit =
    val repo = Path.of(sys.env("SYL_ROOT"))
    val design = Design("examples/formal/checked_skid.syl", "CheckedSkid", cwd = repo)
    design.sim() { dut =>
      dut.reset(drive = Map("up_valid" -> 0, "up_payload" -> 0, "down_ready" -> 0))
      for byte <- Seq(17, 34) do
        dut.waitUntil(8)(_.peek("up_ready").toBoolean)
        dut.step(drive = Map("up_valid" -> 1, "up_payload" -> byte))

      val head = dut / "buffered" / "head"
      assert(head.peek().toInt == 17)
      head.expect(17)
      (dut / "buffered" / "tail").expect(34)

      val result = dut.step(drive = Map("up_valid" -> 0, "down_ready" -> 1),
        read = Seq("down_payload", "buffered.full"), expect = Map("down_valid" -> 1))
      assert(result("down_payload").toInt == 34)
      assert(!result("buffered.full").toBoolean)
    }
```

The [live tests](src/test/scala/syltest/sim_test.scala) also use a Scala
queue to check 64 transfers under randomly chosen stalls.

## Choose a design and sample time

The executable defaults to `SYLC` or `sylc` on PATH. Set `executable` to
choose an absolute compiler path. Source, manifest, resource and memory
overlay paths are relative to the design's `cwd`. For a saved concrete
instance, pass `instance = Some("saved.json")` in place of the top and
parameters. A project can use `Design(top = "Top", manifest = Some("syl.toml"))`.
Use `resources` for declared image paths and `memInits` for memory overlays.
Both accept a map of names to files.

| Call | What it does |
| --- | --- |
| `dut.ports` | Lists physical pins, directions, widths, clocks and reset polarity. |
| `dut.signals("buffered.", pageSize = 32)` | Follows discovery pages without advancing time. For a large hierarchy, use `signalPage` and its `nextOffset` one page at a time. |
| `dut.describe("buffered.head")` | Resolves one exact path with its width, kind and optional source location. |
| `dut.poke("up_valid", true)` | Drives a physical input or inout and settles with no explicit edge. Internal signals are read-only. |
| `(dut / "up" / "payload").poke(34)` | Asks the compiler to resolve a dotted top input path, then drives its physical pin. Duplicate drives through different names are rejected. |
| `dut.transaction(drive = pins, read = Seq("up_ready"))` | Applies all drives at once. With the default empty clock group, this samples before the next pulse. |
| `dut.step(4, clocks = Seq("src_clk", "dst_clk"))` | Pulses both clocks together four times. Omitting clocks from `step` requires a single clock. |
| `dut.reset(cycles = 2, signal = "src_rst", clocks = Seq("src_clk"))` | Asserts according to polarity, pulses twice, then releases without another pulse. Use `cycles = 0` without clocks for an asynchronous reset. |
| `dut.read("down_payload", "down_valid")` | Reads one coherent sample. The first read settles once if needed. Further reads and `peek` leave time unchanged. |
| `dut.waitUntil(8, Seq("dst_clk"))(_.peek("dst_pulse").toBoolean)` | Checks immediately and after each pulse. Returns the number of pulses. A `WaitTimeout` leaves the session usable. |

Both `step` and `transaction` accept `drive`, `clocks`, `read` and `expect`.
An explicit pulse group rises together and then falls together. With
`transaction(repeat = n)` or `step(n)`, checks and reads sample the last
settled iteration. Hardware assertions remain active throughout.
`dut.steps` counts iterations, including clock-free settles. `dut.cycle`
counts committed rising groups. An asynchronous reset or a generated
clock can change state even when no explicit pulse was requested.

Pass unsigned `Int`, `Long`, `BigInt`, `Boolean`, `LogicValue` or plain
MSB-first `01xz` strings. Uppercase X and Z are accepted and normalized
to lowercase. The simulator zero-extends known short values.
Mixed X/Z values need the exact width. Use `.bits` for the normalized word,
`.toBigIntOption` to handle unknowns, or `.toBigInt` for a strict numeric
comparison. `.toInt` and `.toLong` check overflow. `.toBoolean` requires
one known bit.

When an output may start unknown, use
`dut.waitUntil(8)(_.peek("down_payload").toBigIntOption.contains(BigInt(34)))`.
This keeps waiting through unknown samples. Gate the comparison on
`down_valid` as well if only valid data should match.

## Read a FIFO without popping it

In the same sbt project, save this as `src/main/scala/FifoTest.scala` and
run `sbt -batch 'runMain FifoTest'`. A memory read returns consecutive
words, the selected path, the canonical path, the width and the depth.
Use an unsigned 32-bit word address and a count of 1 to 256.

Both `memory` and `readMemory` can read initial contents immediately. They
never settle the circuit or advance the step and cycle counters. Invalid
reads leave the session usable. Even with `failOnX = true`, uninitialized
words retain their unknown bits. A first signal `peek` still settles once.

```scala
import java.nio.file.Path
import syltest.*

object FifoTest:
  def main(args: Array[String]): Unit =
    val design = Design("examples/std/fifo.syl", "SyncFifo",
      params = Map("T_WIDTH" -> 8, "DEPTH" -> 4), cwd = Path.of(sys.env("SYL_ROOT")))
    design.sim() { dut =>
      assert(dut.memory("storage", 0).hasUnknown)
      assert(dut.steps == 0 && dut.cycle == 0)
      dut.reset(drive = Map("push" -> 0, "pop" -> 0, "wdata" -> 0))
      dut.step(drive = Map("push" -> 1, "wdata" -> 17))
      val page = dut.readMemory("storage", 0, 4)
      assert(page.head.toInt == 17)
      assert(page.tail.forall(_.bits == "xxxxxxxx"))
      assert(dut.memory(page.canonicalPath, 0).toInt == 17)
      assert(dut.cycle == 2)
    }
```

## Record and verify a test

Pass `record = Some(path)` to `design.sim`. The file path is relative to
the Scala program's working directory for both recording and
`replaySession`. Create its parent directory first and choose a new file.
Formal artifact paths instead resolve against `design.cwd`. Use absolute
paths when these directories differ. The SDK streams
the complete greeting and accepted requests and replies using the
[shared JSON Lines format](../../docs/verification-protocol.md#record-and-verify-a-session).
The SDK writes the final count only after stdout reaches EOF and the simulator
exits with code 0 after a normal close or code 1 after a terminal failure.
A timeout, extra output or any other exit leaves the recording incomplete.

Call `val result = design.replaySession(path)` on the same design to start
a fresh process. This also reads Python and Rust recordings. The verifier
compares the full greeting and every reply. It rejects changed observations,
extra or missing exchanges, invalid JSON types, duplicate keys and partial
files with `ReplayError`. A matching terminal failure is available as
`result.failure`. Require `result.failure.isEmpty` when expecting a clean run.
Run the original test to repeat host callbacks and Scala assertions.

## Diagnose a failure

- A `SimulationFailure` with `terminal == false` means the simulator rejected
  the entire transaction before changing state. Correct the request and continue.
- Terminal failures include the phase, attempted step, committed cycle and,
  when available, `attemptedCycle`, `path`, `expected`, `actual` and `location`.
  The last accepted step's messages are available as `logs` and `warnings`
  with `logsTruncated` and `warningsTruncated`. Set `strictUnique = true` to
  stop on overlapping unique guards or `failOnX = true` to check unknowns.
- The default I/O deadline is 30 seconds per exchange. For a close or a
  terminal failure, the reply, stdout EOF and process exit share that deadline.
  Change `timeoutMs` on `Design` for longer requests. A `SessionTimeout`
  stops the child without retrying any pulse and leaves the recording
  incomplete. A `ProcessError` retains the tail of stderr in
  `diagnostics` and the exit code when available.
- Use one test thread per session. If your test framework manages its own
  lifecycle, call `design.open()` and always call `close()` in cleanup.
