# Formal Verification in Scala 3

The Scala 3 `syltest` SDK runs SMT-backed proofs, bounded model checks, coverage searches, and counterexample replays directly on the same `Design` value you configure for simulation. Each formal job invokes an isolated `sylc` verification process with its own symbolic initial state, completely independent of any active simulator session.

Because formal jobs and witness replays verify the synthesized hardware model rather than runtime simulation memory overlays, `sylc` rejects any `Design` configured with non-empty `memInits`. Express initial memory contents that matter to a formal property using inline Syl memory initializers in your RTL; to check the bare RTL model of a `Design` that carries simulation overlays, clear them explicitly with `design.copy(memInits = Map.empty)` (noting that un-overlaid memory state will differ from overlaid simulation runs, while `replaySession` continues to honor simulation `memInits`).

## Prerequisites and Running the Formal Suite

Install JDK 17, `sbt`, Cargo, SymbiYosys (`sby`), Yosys (including `yosys-smtbmc`), and Z3 on `PATH`. From the Syl repository root, run the Scala integration and formal suites together:

```sh
python3 -B scripts/test_bindings.py --scala --formal
```

The runner builds a matching `sylc` binary automatically. Once built, you can also invoke the Scala formal suite directly through `sbt`:

```sh
export SYL_ROOT="$PWD"
export SYLC="$SYL_ROOT/target/debug/sylc"
cd bindings/scala
SYL_REQUIRE_FORMAL=1 sbt -batch testFull
```

## Proving a Pipeline Register Under Backpressure

In a [Scala project configured with `syltest`](README.md#using-syltest-in-your-own-sbt-project), save the following program as `src/main/scala/DelayFormalCheck.scala` and run it with `SYL_ROOT` and `SYLC` exported:

```sh
sbt -batch 'runMain DelayFormalCheck'
```

The [`DelayStage`](../../examples/std/pipeline.syl) module captures `payload` whenever `stall` is low, presenting that word on `delayed` at the next active rising clock edge. To state that contract temporally, sample both `payload` and the `!stall` enable condition one active edge in the past:

```scala
import java.nio.file.{Files, Path}
import syltest.*
import syltest.Formal.{bits, check, port}
import syltest.FormalStatus.*

object DelayFormalCheck:
  def main(args: Array[String]): Unit =
    val runDir = Files.createTempDirectory("delay-check-")
    val source = Path.of(sys.env("SYL_ROOT"), "examples/std/pipeline.syl")
    val design = Design(source.toString, "DelayStage", Map("T_WIDTH" -> 8), cwd = runDir)
    val job = design.formal(depth = 8, solver = "z3", timeout = 60)

    val capture = check("capture", port("delayed") === port("payload").past)
      .when(!port("stall").past)
    val proof = job.prove(capture).expect(Proved)
    job.bmc(capture).expect(Bounded)

    val flow = Formal.assume("flow", !port("stall"))
    val reach = Formal.cover("reach", port("delayed") === bits(17, 8)).when(port("valid"))
    job.cover(capture, flow, reach).expect(Covered)
    println(s"Proof directory = ${proof.outDir.get}")

    // Deliberately compare current-cycle ports to trigger and replay a failure.
    val wrong = check("wrong", port("delayed") === port("payload"))
    val bad = job.bmc(wrong).expect(Failed)
    val observed = bad.failure.get
    assert(observed.path == "property.wrong" && observed.cycle == 2)
    val again = bad.replay(
      vcd = Some(Path.of("failure.vcd")),
      stimulusOut = Some(Path.of("drive.json"))
    ).expect(Reproduced)
    assert(again.failure == bad.failure)
    design.replay(bad.counterexample.get).expect(Reproduced)
    println(s"Waveform and stimulus directory = $runDir")
```

### Understanding Verdicts and Symbolic Expressions

- **Verification verdicts:** `Proved` establishes inductive validity for unbounded cycle depths under the active assumptions, whereas `Bounded` confirms safety across the requested prefix of rising edges (including synchronous reset cycles). `Covered` produces a witness trace demonstrating that a target state is reachable. Pair gated assertions with a `cover` check under the same assumptions to confirm that the `.when(...)` enable condition is reachable and the proof does not pass vacuously.
- **Expression DSL:** Host properties sample physical top-level ports immediately before register updates on active rising edges. Compare bit vectors using symbolic equality (`===`) and inequality (`=/=`), combine single-bit conditions with `!`, `&&`, `||`, and `.implies(...)`, and write exact-width unsigned constants with `bits("00010001")` or `bits(17, 8)`. Any property containing `.past` skips evaluation on the first active rising edge after reset. Assumptions—including their `.when(...)` enable guards—may reference only top-level inputs. See the [verification protocol specification](../../docs/verification-protocol.md) for full width, AST nesting, and property document limits.

## Native Counterexample Replay

In `DelayFormalCheck`, the final `wrong` property compares the registered output `delayed` against the combinational input `payload` on the same edge, failing immediately on the first active post-reset edge (`cycle == 2`). Both `bad.replay(...)` and `design.replay(bad.counterexample.get)` re-run the solver's stimulus inside Syl's four-state reference simulator and confirm the identical first violation while exporting `failure.vcd` and `drive.json`.

When inspecting an arbitrary `Failed` report in your own tests, check `nativeStatus` and `counterexample` first. `sylc` emits a portable `counterexample` file once native four-state simulation reproduces the solver's failure trace (for example, differences in uninitialized `x` startup values can leave native confirmation unavailable). Because the portable counterexample embeds the evaluated property definitions alongside input stimulus, replaying a witness requires neither an SMT solver nor the original property JSON file. Replay outcomes distinguish `Reproduced`, `Mismatch` (the expected violation did not recur), `Invalid` (the witness file was rejected), and `Error`.

## Configuring Jobs and Inspecting Evidence

- **Saved parameter instances:** Target pre-resolved parameter bindings with `Design(source, instance = Some("saved.json"))`. If relocating a standalone `.syl` file changes its canonical top path, the SDK verifies the updated module identity via `sylc inspect --instance` before accepting the formal report.
- **Solver defaults and reset prefixes:** Calling `design.prove(...)`, `design.bmc(...)`, or `design.cover(...)` directly uses Yices (`solver = "yices"`), `depth = 16`, and a 60-second solver timeout. Use `design.formal(solver = "z3", resetCycles = Some(2))` to customize the solver, depth, timeout, or synchronous reset prefix once and share that configuration across multiple checks.
- **Stream protocol helpers:** On designs with `Stream` interfaces, `design.formal(assumeStreams = Seq("up"))` constrains upstream senders to hold payload stable across stalls. For coverage, call `job.coverStream("down")` to search for a stall followed by a completed transfer, or `job.coverOutput("valid", flow)` to reach an asserted output pin (each cover job selects exactly one coverage goal).
- **Artifact directories:** Assign a fresh directory per run via `job.copy(outDir = Some(Path.of("proof")))` or leave `outDir` unset to let `sylc` allocate one automatically. Relative paths for `outDir`, replay witness files, `vcd`, and `stimulusOut` all resolve against `design.cwd`—pass absolute paths whenever `design.cwd` points at a shared hardware checkout rather than your test output directory.
- **Strict report verification:** Every completed job exposes `status`, `report`, `diagnostics`, `exitCode`, and `outDir`, keeping `Unreached`, `Unknown`, `Timeout`, `MissingTool`, and `Error` distinct from `Failed`. Before returning a result, the SDK cross-checks the echoed solver configuration, property definitions, saved outcome, and native failure identity against your request, throwing `FormalException` with full compiler diagnostics if the CLI invocation fails without a report or if any reported field disagrees.
