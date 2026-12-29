# Formal checks in Scala 3

Use the same `Design` you use for simulation. Each proof, bounded check or
cover search starts its own `sylc` job, independent of any running simulator.

Simulation memory overlays in `memInits` are rejected for every solver job
and formal witness replay. Use a supported inline Syl memory initializer
when the contents matter to the property. To check only the source model,
explicitly select `design.copy(memInits = Map.empty)`. Its memory contents
can differ from the simulation. Live session replay continues to use the
recorded simulation settings and caller-supplied overlays.

From the repository root, install JDK 17, sbt, Cargo, SymbiYosys (`sby`),
Yosys including `yosys-smtbmc`, and Z3. Put the tools on PATH and run

```sh
python3 -B scripts/test_bindings.py --scala --formal
```

The runner builds the matching compiler. To run the Scala tests directly
with that compiler, use

```sh
export SYLC="$PWD/target/debug/sylc"
cd bindings/scala
SYL_REQUIRE_FORMAL=1 sbt -batch testFull
```

## Check a register under backpressure

Run the following Scala code from `bindings/scala` with `SYLC` set. The
[delay stage](../../examples/std/pipeline.syl) accepts a new payload when
`stall` is low. At the next active rising edge, `delayed` should hold the
accepted word. Sample both the payload and the enable condition one edge
in the past.

```scala
import java.nio.file.{Files, Path}
import syltest.*
import syltest.Formal.{bits, check, port}
import syltest.FormalStatus.*

val runDir = Files.createTempDirectory("delay-check-")
val source = Path.of("../../examples/std/pipeline.syl").toAbsolutePath
val design = Design(source.toString, "DelayStage", Map("T_WIDTH" -> 8), cwd = runDir)
val job = design.formal(depth = 8, solver = "z3", timeout = 60)

val capture = check("capture", port("delayed") === port("payload").past)
  .when(!port("stall").past)
val proof = job.prove(capture).expect(Proved)
job.bmc(capture).expect(Bounded)

val flow = Formal.assume("flow", !port("stall"))
val reach = Formal.cover("reach", port("delayed") === bits(17, 8)).when(port("valid"))
job.cover(capture, flow, reach).expect(Covered)
println(proof.outDir)
```

`Proved` establishes the assertion by induction under the selected assumptions.
`Bounded` checks only the requested prefix of rising edges, including reset.
`Covered` establishes that a goal is reachable. Use a separate cover to check
that an assertion's enable can be true under the same assumptions. A disabled
assertion can pass vacuously.

A property samples physical top ports before register updates. Use `===` and
`=/=` for symbolic equality and inequality. Combine one-bit conditions with
`!`, `&&`, `||` and `.implies(...)`. Supply exact-width unsigned constants
as `bits("00010001")` or `bits(17, 8)`. A property containing `.past` skips
the first active edge after reset. Assumptions may reference only inputs,
including in their enable condition. The [property protocol](../../docs/verification-protocol.md)
lists width, nesting and document limits.

## Replay a failure

Continuing the example, compare the registered output with the current
input. This can fail on the first edge after reset, even for a correct delay
stage.

```scala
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
```

For an arbitrary `Failed` result, inspect `nativeStatus` and `counterexample`
first. Only a native reproduction supplies a portable counterexample. An
unknown initial value can leave native confirmation unavailable. The
counterexample embeds the properties, so replay needs neither a solver nor
the original property file. `Mismatch` means the expected failure did not
recur. `Invalid` means the witness was rejected.

## Choose a job and inspect evidence

- Call `design.formal(solver = "z3", resetCycles = Some(2))` to request two
  synchronous reset edges. Without configuration, `design.prove(...)`,
  `design.bmc(...)` and `design.cover(...)` use Yices, depth 16 and a 60-second
  solver timeout.
- For a design with Stream ports, `design.formal(assumeStreams = Seq("up"))`
  constrains the upstream sender during stalls. Call `job.coverStream("down")`
  for a stall followed by a transfer or `job.coverOutput("valid", flow)` for
  an output going high. Select exactly one goal per cover job.
- Give each run a fresh directory with `job.copy(outDir = Some(Path.of("proof")))`
  or leave it unset to let the compiler create one. Relative paths resolve
  against `design.cwd`.
- Inspect `status`, `report`, `diagnostics`, `exitCode` and `outDir`. The SDK
  checks the requested settings, echoed properties, saved result and native
  failure identity. `Unreached`, `Unknown`, `Timeout`, `MissingTool` and
  `Error` remain distinct outcomes. An invalid CLI request without a report
  or an inconsistent report raises `FormalException` with diagnostics.
