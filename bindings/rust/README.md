# syltest for Rust

Use ordinary Rust integration tests to drive a running Syl design, inspect
internal state and check properties with SymbiYosys. The Rust binding starts
the local `sylc` executable and keeps a single reference simulator alive for
each interactive session.

## Set up a test project

Use Rust 1.88 or newer. In the Syl repository, build the compiler and run
the example. The recording file must be new.

```sh
cargo build --locked -p sylc
export SYLC="$PWD/target/debug/sylc"
cargo run --locked --manifest-path bindings/rust/Cargo.toml --example session -- record skid.jsonl
cargo run --locked --manifest-path bindings/rust/Cargo.toml --example session -- verify skid.jsonl
```

The [example](examples/session.rs) writes two bytes while the receiver is
stalled. It prints `head=00010001 tail=00100010`. Use `record-failure` with
a different file to capture a deliberate mismatch and try `verify` on it.

To use this crate in a separate Cargo project, add the checkout as a path
dependency in that project's `Cargo.toml`.

```toml
[dev-dependencies]
syltest = { path = "/path/to/syl/bindings/rust" }
```

Set `SYLC` to the absolute compiler path, or put `sylc` on PATH. You can
also select a specific compiler with `.sylc(path)`. All design paths in the
examples below assume the Syl repository root. Use `.cwd(repo_root)` on
the design when running from another directory.

### Where tests read and write files

`Design::cwd` changes the working directory of `sylc`. The Rust test process
keeps its own working directory.

| Relative paths | Base directory |
| --- | --- |
| Source, manifest, instance, memory image | `sylc` working directory |
| `formal().out_dir(...)`, `design.replay(...)`, `design.witness(...)`, `vcd(...)`, `stimulus_out(...)` | `sylc` working directory |
| `simulator().record(...)` and `simulator().replay(...)` | Rust test process working directory |

With `.cwd(repo_root)`, default formal jobs write into
`repo_root/target/syl-formal/`. To keep results in your own project, pass
absolute paths to `out_dir` and waveform exports. For example, if `run`
is an absolute temporary directory, use `job.out_dir(run.join("proof"))`
and `design.witness(&example.witness).vcd(run.join("failed.vcd"))`.
Give each solver run a new output directory. The compiler creates its
parents. For recordings, create the parent directory first, then choose
a new filename. Existing recordings are never replaced.

## Drive and observe

This function can be used directly in a Rust integration test file such as
`tests/buffer_test.rs`. Mark the function with Rust's test attribute.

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

The [live suite](tests/rust_live_test.rs) includes an adaptive queue test
that checks the public data stream against a Rust `VecDeque`. It also tests
active-low resets, two clocks, a saved instance and 257-bit words.

| Operation | Behavior |
| --- | --- |
| `Design::new(file, top).param("T_WIDTH", 8)` | Select a concrete parameterized cell. `Design::from_instance(file, json)` uses saved bindings instead. |
| `Design::project(manifest, top)` | Resolve the manifest. Add `.resource("firmware.hex", path)` for a memory override. |
| `dut.ports()` | Discover physical top port names, widths, directions, clocks and reset polarity. |
| `dut.signals("buffered.")?` | List all matching internal paths. `dut.describe("buffered.head")?` resolves one signal with its concrete width and source location. |
| `dut.poke("up_valid", true)?` | Drive a top input and settle. Its exact dotted path (`up.valid`) also works. Internal signals are read-only. |
| `dut.peek("buffered.head")?` | Read a settled signal. A first read settles once. Subsequent reads leave step and cycle counters unchanged. |
| `dut.peek_many(["buffered.head", "buffered.tail"])?` | Read several signals in one request. Full and top-relative paths are accepted. |
| `dut.memory("storage", 0)?` | Read one four-state word. For the first four entries of `SyncFifo` use `dut.read_memory("storage", 0, 4)?`. Memory reads work before the first step and never evaluate logic or advance time. Addresses are zero-based 32-bit word indices. |
| `dut.step()?` or `dut.steps(32)?` | Pulse the unique clock. Repeats are batched in the simulator. |
| `dut.step_on(["src_clk", "dst_clk"])?` | Pulse named clocks simultaneously. Use `dut.steps_on(["dst_clk"], 8)?` to repeat a selected group. |
| `dut.reset_cycles(2)?` | Assert the unique reset using its polarity for two pulses and release it without an extra pulse. For multiple domains use `dut.reset_on("src_rst", ["src_clk"], 2)?`. |
| `dut.reset_cycles(0)?` | Assert and release the unique reset with two clock-free settles, even on a multi-clock design. For a named reset use `dut.reset_on("rst_n", Vec::<&str>::new(), 0)?`. Synchronous registers need a clock pulse to sample reset. |
| `dut.expect("down_valid", true)?` | Perform a clock-free settle and compare the exact four-state value. A mismatch ends this session. |
| `dut.wait_until(8, predicate)?` | Test the current state and wait for at most eight more pulses of the unique clock. Use `dut.wait_until_on(["dst_clk"], 8, predicate)?` to wait on a specific domain. A wait timeout leaves the simulator usable. |

For `poke` and `Step::drive`, `up_payload` and `up.payload` select the same
input on `CheckedSkid`. The first use of a dotted name checks the simulator's
signal descriptions and caches the matching physical input. Using both
spellings in one transaction is a duplicate drive. Physical names skip
these metadata requests. Use physical names for clocks and formal ports.

`Step::new()` starts with no clocks. A step applies all drives together,
settles combinational logic, pulses any selected clocks as a group, and
samples after the falling edges settle. Empty clock lists still allow
asynchronous effects. A step with `.repeat(n)` executes 1 to 100,000 times.
Requested reads and expectations apply to the last sample. Design assertions
remain active on every edge. Read `dut.logs()` and `dut.warnings()` after a
step for DUT messages and warnings. Each has a corresponding truncation flag.

Integers must be nonnegative. Use a bit string for arbitrary widths.
Known values are zero-extended. If a word contains `x` or `z`, specify every
bit. `Bits::bits()` preserves all four states and leading zeros. `as_bool()`
requires one known bit. `as_u64()` and `as_u128()` report unknowns and
numeric overflow.

## Failures and portable recordings

Select `design.simulator().timeout(duration).record(path).open()?` for an
explicit per-request deadline and a new JSON Lines recording. The default
deadline is 30 seconds. A rejected validation request leaves the trajectory
unchanged. `Error::failure()` provides the phase, signal, attempted edge
when available, step and committed cycle. Assertion and expectation failures
stop the trajectory. A broken exchange is never retried automatically.

Use `dut.close()?` to check clean shutdown. A terminal simulation failure
finishes its recording before returning the error. If a Rust assertion
panics, the session tries to close during unwinding so that the completed
interactions can still be replayed. The full greeting binds the design,
parameters, memory and strictness options. The stream contains accepted
requests and replies, the first terminal failure if any, and a final count.
Verification requires the final count, matching replies, a clean end of
stdout and the expected process exit code (0 on close, 1 on a terminal
failure). A transport timeout leaves an incomplete recording.

```rust
use syltest::{Design, Result};

fn verify_another_run() -> Result<()> {
    let design = Design::new("examples/formal/checked_skid.syl", "CheckedSkid");
    let verified = design.simulator().replay("skid.jsonl")?;
    assert!(verified.failure.is_none(), "{:?}", verified.failure);
    Ok(())
}
```

Python and Scala can verify the same `syltest.session` v1 file.
`Simulator::replay` checks recorded interactions with the design supplied
by the caller. Rust callbacks and assertions that only exist in the host
program require running that program again. For an intentional mismatch,
check `verified.failure` for the expected error code and phase.

## Prove, cover and replay a counterexample

Install SymbiYosys, Yosys and a supported SMT solver on PATH. The examples
use Z3. The compiler's default is Yices. Each job gets its own solver
environment and initial state, independent of any interactive simulation.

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

    // Deliberately reverse the same assertion and check the first failing edge.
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

A host property refers to physical top ports and exact-width binary
literals using `port("q")` and `bits("0011")`. Use `uint(17, 8)?` for
a zero-padded integer. It rejects negative values and overflow. Supply
a binary string for values larger than `u128`. Compose expressions with
`eq`, `neq`, `!`, `and`, `or` and `implies`. The compiler checks widths and
names. Formal sampling occurs before active rising edges. A property with
`past()` skips the first active sample and can refer back one edge.
Use a single `.when(a.and(b))` to require both conditions. Repeating
`.when()` on one property is an error. Assumptions, including their
enables, may only constrain inputs. Clocks
and resets are managed by the formal harness. Choose one coverage goal
per cover run. One job may include up to 64 properties, with 32 levels
of nesting and 1,024 total expression nodes including enables.

For designs with Syl assertions, use `design.formal().prove()?`. A stream
sink can be constrained with `assume_stream("up")` and an output stream
exercised with `cover_stream("down")`. See the
[real solver tests](tests/rust_formal_test.rs) for working examples.

The SDK checks that a report matches the submitted properties, coverage
goal, host assertion list, explicit parameters, stream assumptions and
solver settings. For a saved instance, it checks the module and every
effective parameter, including defaults. If a standalone source moved,
the SDK confirms its new top through `sylc inspect --instance`.
Always check the exact status or call `require`. A completed job may have
failed, timed out or found only a bounded result. `Status::Proved` requires
an induction proof. `Status::Bounded` means no violation within the tested
depth. `Status::Covered` and `Status::Unreached` describe reachability
within the bound. `Status::Failed` is distinct from `Unknown`, `Timeout`,
`MissingTool` and `Error`. `report.counterexample()?` additionally requires
native confirmation. Inspect `report.out_dir`, `report.stderr` and
`report.raw` for full evidence. `design.witness(path).vcd(output).run()?`
exports a native waveform during standalone formal replay.

## Run the SDK tests

From the Syl repository root with `SYLC` set as above, use the following
commands. Test features select whole integration suites. A missing required
tool causes the selected suite to fail.

```sh
cargo test --locked --manifest-path bindings/rust/Cargo.toml
cargo test --locked --manifest-path bindings/rust/Cargo.toml --features live-tests
cargo test --locked --manifest-path bindings/rust/Cargo.toml --features live-tests,formal-tests
```
