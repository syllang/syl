# `syltest` for Scala 3

`syltest` lets you drive Syl hardware designs, inspect registers deep inside child modules, and validate RTL against golden Scala reference models using clean, scoped Scala 3 APIs. Every `design.sim() { dut => ... }` block manages an isolated four-state reference simulator process, while the companion [formal verification guide](FORMAL.md) covers inductive proofs, bounded checks, and counterexample replay with SymbiYosys and Z3.

## Quickstart Example

Start in the Syl repository root with JDK 17, `sbt`, and Cargo installed (the Scala binding project pins Scala `3.3.4` and `sbt` `2.0.8`). Build `sylc`, then record and replay both a passing run and an intentional mismatch using fresh recording filenames:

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

[`SessionExample.scala`](src/main/scala/syltest/SessionExample.scala) holds the downstream receiver stalled while pushing `17` and `34`, printing the internal skid-buffer registers (`head=00010001 tail=00100010`). The `record-failure` subcommand deliberately asserts that `buffered.full` is clear while both slots are occupied, and `verify` confirms that a fresh simulator reproduces the identical mismatch on cycle 3.

To run the repository's Scala integration test suite from the root directory, invoke `python3 -B scripts/test_bindings.py --scala` (append `--formal` when the [formal solver tools](FORMAL.md) are on `PATH`), or run `sbt -batch testFull` directly inside `bindings/scala` with `SYLC` exported (process tests require a POSIX shell).

## Using `syltest` in Your Own `sbt` Project

To add `syltest` to a standalone Scala 3 test project while keeping the SDK and `sylc` compiler synchronized in lockstep, reference `bindings/scala` as an `sbt` `RootProject` in your `build.sbt` (keeping `SYL_ROOT` and `SYLC` exported as above):

```scala
scalaVersion := "3.3.4"
lazy val sdk = RootProject(file(sys.env("SYL_ROOT") + "/bindings/scala"))
lazy val root = project.in(file(".")).dependsOn(sdk)
```

When re-running tests after editing `.syl` hardware files or rebuilding `sylc` without changing Scala sources, invoke `sbt -batch testFull` so `sbt` 2 executes the full suite rather than serving cached JVM test results.

Save the following program as `src/main/scala/BufferTest.scala` and run `sbt -batch 'runMain BufferTest'`. The producer waits for `up_ready` before offering each byte while the downstream consumer is stalled, verifies the internal `head` and `tail` registers, and then drains one transfer to check the public output stream:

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

For randomized scoreboard testing, see [`sim_test.scala`](src/test/scala/syltest/sim_test.scala), which verifies 64 backpressured transfers against a Scala reference queue under random upstream and downstream stalls.

## Design Configuration, Simulation Controls, and Four-State Values

`Design` resolves the compiler binary from `executable` when specified, falling back to `SYLC` or `sylc` on `PATH`. Relative paths for hardware sources, project manifests, declared resources, and memory overlays resolve against `design.cwd`. You can load pre-saved parameter bindings via `instance = Some("saved.json")` in place of `top` and `params`, or target a Cargo-style Syl workspace via `Design(top = "Top", manifest = Some("syl.toml"))`. Pass `Map`s of logical names to file paths in `resources` for declared resource images and `memInits` for runtime simulation memory overlays.

### Session Operations Reference

| Method Call | Behavior |
| --- | --- |
| `dut.ports` | Lists physical top-level pins with their directions, bit widths, clock markers, and reset polarities. |
| `dut.signals("buffered.", pageSize = 32)` | Streams paginated signal hierarchy metadata without advancing time (`signalPage` with `nextOffset` fetches single pages manually on large hierarchies). |
| `dut.describe("buffered.head")` | Resolves an exact signal path with its bit width, kind, and optional source location. |
| `dut.poke("up_valid", true)` | Drives a physical top-level input or inout and settles combinational logic without pulsing a clock; internal signals are read-only. |
| `(dut / "up" / "payload").poke(34)` | Resolves a dotted top-level source path to its physical pin and drives it (driving the same pin under two spellings in one transaction is rejected). |
| `dut.transaction(drive = pins, read = Seq("up_ready"))` | Applies all drives atomically and settles; with the default empty `clocks` sequence, samples combinational outputs prior to the next clock edge. |
| `dut.step(4, clocks = Seq("src_clk", "dst_clk"))` | Pulses both clock domains together four times (omitting `clocks` requires a single-clock module). |
| `dut.reset(cycles = 2, signal = "src_rst", clocks = Seq("src_clk"))` | Asserts reset using its declared polarity, pulses the clock group twice, and releases reset cleanly; pass `cycles = 0` without `clocks` for an asynchronous reset settle. |
| `dut.read("down_payload", "down_valid")` | Fetches a coherent multi-signal snapshot, performing one initial settle on an untouched session and leaving time unchanged on subsequent reads or `peek`s. |
| `dut.waitUntil(8, Seq("dst_clk"))(_.peek("dst_pulse").toBoolean)` | Checks the predicate immediately and after each pulse up to the bound, returning elapsed pulses or throwing `WaitTimeout` (which leaves the session open). |

### Time Advancement and `LogicValue` Conversions

Both `step` and `transaction` accept `drive`, `clocks`, `read`, and `expect`. Clocks in an explicit pulse group rise simultaneously and fall simultaneously. When repeating transactions via `transaction(repeat = n)` or `step(n)`, `read` and `expect` evaluate on the final settled iteration while hardware assertions inside the RTL remain active across every intermediate edge. `dut.steps` counts total transactions (including clock-free settles), whereas `dut.cycle` counts committed rising-edge groups—note that asynchronous resets or internally generated clocks can update stateful elements even without an explicit top-level clock pulse.

Drive and expectation calls accept unsigned `Int`, `Long`, `BigInt`, `Boolean`, `LogicValue`, or case-insensitive MSB-first `01xz` strings (normalized to lowercase). Known values narrower than the target signal zero-extend automatically, while strings containing `x` or `z` must specify the full signal width. On a sampled `LogicValue`:
- `.bits` returns the normalized lowercase four-state bit string.
- `.toBigIntOption` returns `None` when any bit is `x` or `z`, making it ideal for polling registers that start uninitialized—for example, `dut.waitUntil(8)(_.peek("down_payload").toBigIntOption.contains(BigInt(34)))` keeps waiting across unknown startup cycles (combine with `down_valid` when waiting specifically for valid transfers).
- `.toBigInt`, `.toInt`, and `.toLong` perform strict numeric conversions (checking width overflow on `Int` and `Long`), and `.toBoolean` requires a single known bit.

## Non-Destructive Memory Inspection

`dut.memory(path, addr)` and `dut.readMemory(path, start, count)` let you inspect internal RAM and FIFO arrays without popping entries or perturbing circuit state. Supply an unsigned 32-bit word address and a batch count between `1` and `256`; `readMemory` returns the requested word slice along with the requested path, resolved `canonicalPath`, word width, and memory depth.

Memory reads work immediately at cycle 0 prior to reset, never settle combinational logic or advance `steps` and `cycle`, leave the session usable if an out-of-range query is rejected, and preserve `x` bits on uninitialized entries even when `failOnX = true` (whereas the first signal `peek` still performs an initial settle). Save this example as `src/main/scala/FifoTest.scala` and run `sbt -batch 'runMain FifoTest'`:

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

## Recording and Verifying Portable Sessions

Pass `record = Some(path)` to `design.sim` to capture a portable trace in the [shared JSON Lines session format](../../docs/verification-protocol.md#record-and-verify-a-session). Both `record` and `design.replaySession(path)` resolve relative paths against the Scala JVM process's working directory (unlike formal artifact paths, which resolve against `design.cwd`—prefer absolute `Path`s whenever those directories differ). Create the parent directory beforehand and supply a fresh filename. The SDK streams the full simulator greeting and every accepted request/reply pair, writing the closing exchange count only after stdout reaches EOF and `sylc` exits with `0` (normal close) or `1` (terminal simulation failure); timeouts, extra stdout bytes, or unexpected exit codes leave the recording incomplete.

Calling `val result = design.replaySession(path)` spawns a fresh simulator and verifies recordings produced by Scala, Python, or Rust. The verifier checks the entire greeting and every reply, throwing `ReplayError` on divergent signal values, missing or extra exchanges, malformed JSON types, duplicate object keys, or truncated files. When replaying a run that ended in a terminal hardware or expectation failure, `result.failure` holds the verified failure record; assert `result.failure.isEmpty` when expecting a clean session. Because recordings capture protocol exchanges with `sylc`, run the Scala test itself whenever you need to re-execute host-side Scala callbacks and assertions.

## Diagnosing Failures and Managing Session Lifecycle

- **Recoverable vs. terminal failures:** A `SimulationFailure` with `terminal == false` indicates `sylc` rejected an invalid request during preflight checks without mutating circuit state, allowing the session to continue. Terminal failures halt the trajectory and report the failure phase, attempted step, committed cycle, and—when applicable—`attemptedCycle`, `path`, `expected`, `actual`, and `location`.
- **Runtime logs and strictness checks:** Inspect `dut.logs` and `dut.warnings` (with `logsTruncated` and `warningsTruncated`) for messages emitted during the last accepted step. Pass `strictUnique = true` to halt immediately on overlapping `select unique` guards, or `failOnX = true` to trap unknown `x` propagation on checked control paths.
- **Deadlines and process errors:** Exchanges default to a 30-second I/O deadline (`timeoutMs` on `Design`); during close or terminal failure, the final reply, stdout EOF, and child process exit share that deadline. A `SessionTimeout` terminates the simulator subprocess immediately without retrying pulses and leaves any active recording incomplete, while `ProcessError` preserves trailing `stderr` output in `diagnostics` alongside the exit code when available.
- **Thread safety and manual teardown:** Each simulator session is owned by a single test thread. If your test runner manages setup and teardown hooks separately rather than wrapping tests in `design.sim() { ... }`, acquire a session with `val dut = design.open()` and ensure `dut.close()` always runs in your cleanup hook.
