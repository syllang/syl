# `syltest` for Rust

`syltest` lets you test Syl hardware designs inside standard `cargo test` integration suites. Each interactive session spawns `sylc` and maintains a persistent four-state reference simulator subprocess, while the formal verification builder drives SymbiYosys proofs, bounded model checks, coverage searches, and native counterexample replay from strongly typed Rust builders.

## Quickstart and Project Setup

Using Rust 1.88 or newer from the Syl repository root, build `sylc` and run the bundled session recording and verification example (passing a fresh filename for the recording):

```sh
cargo build --locked -p sylc
export SYLC="$PWD/target/debug/sylc"
cargo run --locked --manifest-path bindings/rust/Cargo.toml --example session -- record skid.jsonl
cargo run --locked --manifest-path bindings/rust/Cargo.toml --example session -- verify skid.jsonl
```

The [`examples/session.rs`](examples/session.rs) program stalls the downstream receiver on `CheckedSkid`, writes `17` and `34` into the upstream port, and prints the internal buffer registers (`head=00010001 tail=00100010`). You can also invoke `record-failure` with a new filename to record an intentional expectation mismatch and confirm that `verify` reproduces the exact failure metadata.

To depend on `syltest` from a separate Cargo project, add a path dependency in your `Cargo.toml`:

```toml
[dev-dependencies]
syltest = { path = "/path/to/syl/bindings/rust" }
```

`Design` discovers the compiler via `.sylc(path)` when configured explicitly, falls back to the `SYLC` environment variable, and otherwise searches `PATH`. All relative hardware paths in the examples below assume the Syl repository root; call `.cwd(repo_root)` on `Design` when running tests from an external crate.

### Working Directories and Artifact Paths

`Design::cwd` configures the working directory of the spawned `sylc` child process without altering your Rust test binary's working directory:

| Relative Path Argument | Base Working Directory |
| --- | --- |
| Hardware sources, project manifests, saved instance JSON, memory images | `sylc` working directory (`Design::cwd`) |
| `formal().out_dir(...)`, `design.replay(...)`, `design.witness(...)`, `vcd(...)`, `stimulus_out(...)` | `sylc` working directory (`Design::cwd`) |
| `simulator().record(...)` and `simulator().replay(...)` | Rust test process working directory |

When `.cwd(repo_root)` points at a shared Syl checkout, formal jobs without an explicit `out_dir` default to `repo_root/target/syl-formal/`. To keep solver artifacts and waveforms inside your own test crate or temporary directory `run`, pass absolute paths such as `job.out_dir(run.join("proof"))` and `design.witness(&example.witness).vcd(run.join("failed.vcd"))`. Give every solver run a fresh output directory (`sylc` creates missing parent directories automatically). For session recordings, create the parent directory beforehand and pass a new file path—existing recording files are never overwritten.

## Driving and Observing a Live Design

Drop functions like `second_write_keeps_the_head` directly into an integration test file such as `tests/buffer_test.rs` under `#[test]`:

```rust
use syltest::{Design, Result, Step};

fn second_write_keeps_the_head() -> Result<()> {
    let design = Design::new("examples/formal/checked_skid.syl", "CheckedSkid");
    let mut dut = design.sim()?;
    dut.reset()?;

    dut.apply(Step::new()
        .drive("up.valid", true)
        .drive("down.ready", false)
        .drive("up.payload", 17)
        .clock("clk"))?;

    dut.wait_until(8, |d| d.peek("up_ready")?.as_bool())?;
    dut.poke("up_payload", 34)?;
    assert!(!dut.peek("buffered.full")?.as_bool()?);
    let sample = dut.apply(Step::new()
        .clock("clk")
        .read("buffered.head")
        .read("buffered.tail")
        .expect("buffered.full", true)
        .expect("down_payload", 17))?;
    assert_eq!(sample.get("buffered.head")?.as_u64()?, 17);
    assert_eq!(sample.get("buffered.tail")?.as_u64()?, 34);
    dut.close()
}
```

For broader patterns—including checking a data stream against a Rust `VecDeque` reference model, driving active-low resets and dual clock domains, loading saved parameter instances, and manipulating 257-bit words—explore [`tests/rust_live_test.rs`](tests/rust_live_test.rs).

### Simulation Operations Reference

| Operation | Behavior |
| --- | --- |
| `Design::new(file, top).param("T_WIDTH", 8)` | Elaborates a parameterized module, whereas `Design::from_instance(file, json)` loads pre-saved parameter bindings. |
| `Design::project(manifest, top)` | Loads a `syl.toml` project manifest; chain `.resource("firmware.hex", path)` to bind declared memory resource files. |
| `dut.ports()` | Inspects physical top-level pin names, bit widths, directions, clock markers, and reset polarities. |
| `dut.signals("buffered.")?` | Lists matching internal hierarchy paths; `dut.describe("buffered.head")?` resolves a single signal's width and source span. |
| `dut.poke("up_valid", true)?` | Drives a top-level input (by physical pin or exact dotted source path like `up.valid`) and settles combinational logic; internal paths are read-only. |
| `dut.peek("buffered.head")?` | Reads a signal's four-state value, performing one initial settle on an untouched session and leaving step/cycle counters unchanged thereafter. |
| `dut.peek_many(["buffered.head", "buffered.tail"])?` | Samples a coherent multi-signal snapshot in one round-trip, accepting full or top-relative paths. |
| `dut.memory("storage", 0)?` | Reads one four-state RAM word at a zero-based `u32` index (`dut.read_memory("storage", 0, 4)?` reads a slice) without evaluating logic or advancing time, even prior to the first step. |
| `dut.step()?` or `dut.steps(32)?` | Pulses a single-clock design once or batches multiple pulses inside the simulator engine. |
| `dut.step_on(["src_clk", "dst_clk"])?` | Pulses named clock domains together as a simultaneous edge group (`dut.steps_on(["dst_clk"], 8)?` repeats the group). |
| `dut.reset_cycles(2)?` | Asserts the unique reset using its declared polarity across two clock pulses and releases it cleanly; use `dut.reset_on("src_rst", ["src_clk"], 2)?` on multi-domain modules. |
| `dut.reset_cycles(0)?` | Asserts and releases an asynchronous reset across two clock-free settles (use `dut.reset_on("rst_n", Vec::<&str>::new(), 0)?` for a named reset; synchronous flip-flops still require a clock edge). |
| `dut.expect("down_valid", true)?` | Settles combinational logic without a clock pulse and verifies the exact four-state value, terminating the session on mismatch. |
| `dut.wait_until(8, predicate)?` | Evaluates `predicate` immediately and across at most eight pulses of the unique clock (`wait_until_on` selects specific clocks); timeouts leave the session open and usable. |

### Naming, Transaction Semantics, and Four-State Values

In `poke` and `Step::drive`, physical names (`up_payload`) and dotted source aliases (`up.payload`) resolve to the same top-level input. The first time a session encounters a dotted name, it queries signal metadata once and caches the underlying physical port; supplying both spellings in the same `Step` is rejected as a duplicate drive. Using physical port names directly skips metadata lookup, and physical names are always required for clocks and formal expressions.

`Step::new()` starts with an empty clock list. Applying a `Step` drives all specified inputs together, settles combinational logic, pulses any requested clocks simultaneously, and samples outputs once falling edges settle (an empty clock list still evaluates combinational paths and asynchronous resets). Chaining `.repeat(n)` repeats the transaction between `1` and `100,000` times inside the simulator: requested `read`s and `expect`s inspect the final iteration, while in-design Syl assertions check every intermediate edge. After stepping, inspect `dut.logs()` and `dut.warnings()` (alongside their truncation flags) for runtime messages and nonfatal diagnostics.

Numeric literals passed to drives and expectations must be nonnegative; use bit strings for arbitrary widths beyond Rust's integer types. Known values narrower than the target signal zero-extend automatically, whereas strings containing `x` or `z` must specify every bit explicitly. On sampled `Bits` values, `.bits()` returns the exact four-state string including leading zeros, `.as_bool()` requires a single known bit, and `.as_u64()` / `.as_u128()` report an error on unknown bits or width overflow.

## Error Handling and Portable Session Recordings

Configure per-request deadlines (defaulting to 30 seconds) and JSON Lines recording through the simulator builder: `design.simulator().timeout(duration).record(path).open()?`. Preflight request validation failures return an error without advancing or mutating the simulation trajectory. When a hardware assertion or expectation fails, `Error::failure()` supplies the exact failure phase, signal path, attempted edge (when applicable), step count, and committed cycle, halting the session without automatic retries.

Call `dut.close()?` at the end of a test to verify clean simulator shutdown. Terminal simulation failures flush and close the recording before returning `Err`, and if a host Rust assertion panics mid-test, `Drop` attempts a clean session shutdown during stack unwinding so all completed exchanges remain replayable.

Every `syltest.session` v1 file records a complete greeting (binding source digests, parameter choices, memory initializers, and strictness flags), each accepted request/reply pair, the terminal failure record if one occurred, and a final exchange count. Replaying a recording verifies the greeting, every response, the final count, clean stdout EOF, and the expected process exit code (`0` on clean close, `1` on terminal failure; transport timeouts leave recordings incomplete):

```rust
use syltest::{Design, Result};

fn verify_another_run() -> Result<()> {
    let design = Design::new("examples/formal/checked_skid.syl", "CheckedSkid");
    let verified = design.simulator().replay("skid.jsonl")?;
    assert!(verified.failure.is_none(), "{:?}", verified.failure);
    Ok(())
}
```

Recordings are interchangeable across the Python, Rust, and Scala clients. `Simulator::replay` validates the recorded hardware interactions against the caller's `Design` configuration (inspect `verified.failure` when replaying a deliberate mismatch); re-run the host Rust test binary itself whenever you also want to re-execute Rust-side closures and `assert_eq!` checks.

## Formal Verification and Counterexample Replay

Formal jobs require SymbiYosys (`sby`), Yosys with `yosys-smtbmc`, and a supported SMT solver on `PATH`. `sylc` defaults to Yices (`Solver::Yices`), while the example below selects `Solver::Z3`. Every formal run executes in an isolated solver environment with its own symbolic initial state, completely independent of any live simulator session:

```rust
use syltest::{Design, Result, formal::{Property, Solver, Status, port, uint}};

fn verify_delay() -> Result<()> {
    let design = Design::new("examples/std/pipeline.syl", "DelayStage")
        .param("T_WIDTH", 8);
    let job = design.formal().solver(Solver::Z3).depth(8);

    let captured = port("delayed").eq(port("payload").past());
    let advanced = !port("stall").past();
    let property = Property::assert("captured", captured.clone()).when(advanced.clone());
    job.clone().property(property).prove()?.require(Status::Proved)?;

    // Flip the assertion to trigger a violation and replay the counterexample natively.
    let wrong = Property::assert("reversed", !captured).when(advanced);
    let report = job.clone().property(wrong).bmc()?;
    let example = report.counterexample()?;
    let replay = design.replay(&example.witness)?;
    assert_eq!(replay.reproduced()?, &example.failure);

    job.assume("flowing", !port("stall"))
        .cover_named("transferred", port("valid").and(port("delayed").eq(uint(17, 8)?)))?
        .require(Status::Covered)
}
```

### Property Expressions and Protocol Constraints

Host formal properties address physical top-level ports via `port("q")` and exact-width binary constants via `bits("0011")` or `uint(17, 8)?` (`uint` rejects negative inputs and overflow; pass a binary string to `bits(...)` for constants wider than `u128`). Compose expressions using `.eq(...)`, `.neq(...)`, `!`, `.and(...)`, `.or(...)`, and `.implies(...)`, which `sylc` width-checks against the elaborated module.

Properties sample immediately before active post-reset rising edges. Expressions using `.past()` look back one active rising edge and skip evaluation on the first active post-reset edge. Combine multiple enable conditions into a single `.when(a.and(b))` call—invoking `.when(...)` more than once on the same `Property` returns an error. Assumptions and their `.when(...)` enables may constrain only top-level inputs, while clocks and resets remain managed by the formal harness. Each cover run targets a single coverage goal, and a formal job accepts up to 64 properties with at most 32 nesting levels and 1,024 total AST expression nodes (including enables).

To prove inline assertions already written inside Syl source files, call `design.formal().prove()?` directly. Stream interfaces can be constrained with `.assume_stream("up")` and exercised with `.cover_stream("down")`; see [`tests/rust_formal_test.rs`](tests/rust_formal_test.rs) for end-to-end solver tests.

### Verdicts, Report Integrity, and Waveform Export

Before returning a `FormalReport`, the SDK verifies that `sylc`'s structured report matches the submitted properties, coverage goal, host assertion list, explicit parameters, stream assumptions, and solver configuration (for `Design::from_instance`, it verifies the module identity and every effective parameter including defaults; if a standalone source file moved, it confirms the canonical top path through `sylc inspect --instance`).

Always check the returned status explicitly or chain `.require(...)`, because a finished solver process can return any of the nine distinct verdicts:
- `Status::Proved` (unbounded inductive proof) vs. `Status::Bounded` (no failure within `depth` edges).
- `Status::Covered` vs. `Status::Unreached` (reachability within `depth`).
- `Status::Failed`, `Status::Unknown`, `Status::Timeout`, `Status::MissingTool`, and `Status::Error`.

Calling `report.counterexample()?` extracts the failure witness once confirmed by native four-state replay. Full solver evidence remains accessible via `report.out_dir`, `report.stderr`, and `report.raw`, and `design.witness(path).vcd(output).run()?` exports a VCD waveform from any standalone witness file without invoking an SMT solver.

## Running the Rust SDK Tests

From the Syl repository root with `SYLC` set to your matching compiler binary, run the offline unit tests, add `live-tests` for reference-simulator integration suites, or enable both `live-tests` and `formal-tests` to exercise real SymbiYosys/Z3 jobs (missing tools fail the selected suite immediately):

```sh
cargo test --locked --manifest-path bindings/rust/Cargo.toml
cargo test --locked --manifest-path bindings/rust/Cargo.toml --features live-tests
cargo test --locked --manifest-path bindings/rust/Cargo.toml --features live-tests,formal-tests
```
