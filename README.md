# Syl

Syl is a typed hardware description language that compiles to SystemVerilog. Describe a circuit, simulate it, and follow a waveform back to the signal that drove it. The compiler and language server share an incremental analysis engine.

Syl checks signal widths, interface directions and conflicting drivers. You can use generic cells, compile-time functions, static loops and conditional elaboration. The language and public APIs are still evolving.

This cell describes an eight-bit combinational incrementer.

```syl
cell Increment(x: in UInt<8>, y: out UInt<8>) {
    y := x + 1
}
```

Visit the [Syl documentation](https://syllang.com) for the language guide and use the examples in this checkout with the matching compiler.

The [upgrade guide](docs/upgrade.md) maps changes in this checkout to commands, examples and compatibility notes.

## Quick start

Install Rust with `rustup`. The minimum supported version is 1.88. These commands use a Unix shell, the repository root and Cargo's default target directory. They run entirely on the native simulator.

The example is a two-entry skid buffer. When the receiver pauses, the buffer must hold the first item and preserve the order of both items.

```sh
cargo build --locked -p sylc
mkdir -p target/tour
target/debug/sylc instance examples/std/skid.syl --top SkidBuffer --param T_WIDTH=8 --out target/tour/skid8.json
target/debug/sylc check examples/std/skid.syl --instance target/tour/skid8.json
target/debug/sylc test examples/std/skid.syl --plan examples/verification/skid_test.json --replay target/tour/skid.json
target/debug/sylc sim examples/std/skid.syl --instance target/tour/skid8.json --stimulus target/tour/skid.json --vcd target/tour/skid.vcd
target/debug/sylc trace examples/std/skid.syl --instance target/tour/skid8.json --vcd target/tour/skid.vcd --signal std.skid.SkidBuffer.down.payload --changes
target/debug/sylc emit examples/std/skid.syl --instance target/tour/skid8.json --out target/tour/skid.sv --source-map target/tour/skid.map.json
```

The plan uses seed `42`. Over seven rising edges the scoreboard matches both payloads in order, and the coverage report counts two stalled samples and two transfers. The replay contains ten steps, including input changes between edges.

The trace links `std.skid.SkidBuffer.down.payload` to its Syl source. Look for `00010001` at tick `#4` and `00100010` at `#15`. Those timestamps mark changes in the data. A transfer requires both `valid` and `ready` on the active clock edge.

The plan sets `T_WIDTH=8`. The saved instance selects the same eight-bit payload for checking, simulation, tracing and RTL emission. To generate a reusable template instead, replace `--instance target/tour/skid8.json` with `--top SkidBuffer` in the emit command. The template defaults to one bit. The [source map](crates/sylc/src/source_map.rs) relates generated RTL names to Syl declarations.

If you have the extracted toolchain archive, run `python3 -I -B examples/onboarding/run.py --out-dir first-run` from its root with a new output directory. This offline exercise also reproduces a failing test and boots the RV32IM demo.

## Write tests in Python, Rust or Scala

[Start with the verification SDKs](bindings/README.md) to run a live simulation, read
internal registers and choose the next input from the result. You can also express
properties in your test language, run a proof or bounded check and replay a
counterexample. To try one SDK from this checkout, run
`python3 -B scripts/test_bindings.py --python` or substitute `--rust` or `--scala`.
Add `--formal` to exercise the solver as well.

## Automation and diagnostics

```bash
target/debug/sylc capabilities --json
target/debug/sylc explain E_MIDDLE_DUPLICATE_HARDWARE_DRIVER --json
python3 -I -B -O examples/agent/diagnose.py --sylc target/debug/sylc
```

`capabilities --json` describes the commands and outputs of the installed compiler. `explain` gives a cause, a suggested correction and an example for a known diagnostic. Use `--diagnostics-format json` to collect a versioned diagnostic report on stderr separately from command output. For scripts that also handle argument errors, use `--machine` and read the structured status on stderr alongside the exit code.

The optional [Python 3 example](examples/agent/diagnose.py) checks the source locations of a duplicate driver before editing its own disposable project. It tests the result and checks the waveform and RTL mapping. It needs no model service.

## Examples, verification, and editor support

In a project with versioned dependencies, `sylc deps check --offline` verifies the locked sources and IP files. Only explicit `deps update` or `deps fetch` commands can acquire Git dependencies. See the [CLI guide](crates/sylc/README.md) for command details.

- [`examples/std`](examples/std), [`examples/mvp`](examples/mvp), and [`examples/minimal_features.syl`](examples/minimal_features.syl) cover standard library modules and core language features.
- [Verification plans](examples/verification), [formal properties](examples/formal) and [Python and RTL models](examples/models) exercise complementary checks. The [conformance suite](conformance/README.md) records compiler expectations.
- [`examples/csr`](examples/csr), [`examples/dsp`](examples/dsp), and [`examples/dma`](examples/dma) provide register blocks, DSP pipelines, and a single-ID AXI DMA design.
- The [iCEBreaker serial logger](examples/boards/icebreaker) and [five-stage RV32IM SoC](examples/rv32) include FPGA build and simulation checks. The core halts on traps and omits privileged execution and interrupts.
- Build the server with `cargo build --locked -p syl_lsp` and connect an editor to `target/debug/syl_lsp` over stdio. The [VS Code extension](editors/vscode) also supports signal and RTL navigation.
- [`scripts/hardware_gate.py`](scripts/hardware_gate.py) and [`scripts/quality_gate.sh`](scripts/quality_gate.sh) drive external EDA, formal, and repository validation checks.

The quality gate needs Python 3, Bash, ripgrep, Verilator, GNU Make and a C++ compiler in addition to Rust. Use `python3 scripts/hardware_gate.py --help` to select hardware checks. A selected group requires all its tools. The [hardware workflow](.github/workflows/hardware.yml) shows the pinned Linux toolchain, including Yosys, Icarus, SymbiYosys, solvers, nextpnr and LLVM.

## Workspace architecture

The workspace follows a one-way dependency order from shared foundation crates to application boundaries.

| Layer | Crates | Responsibility |
| --- | --- | --- |
| Foundation | [`syl_span`](crates/syl_span), [`syl_sv_names`](crates/syl_sv_names) | Source spans, coordinates, diagnostics, and SystemVerilog naming rules |
| Syntax | [`syl_syntax`](crates/syl_syntax) | Lexer, parser, error recovery, and lossless CST/AST |
| HIR and CSR | [`syl_hir`](crates/syl_hir), [`syl_csr`](crates/syl_csr) | Stable HIR IDs and `SimpleBus` register-map CSR definitions |
| Semantics and HWIR | [`syl_sema`](crates/syl_sema), [`syl_hw`](crates/syl_hw) | Resolution, types, capabilities, const evaluation, TIR, and backend-neutral HWIR |
| Elaboration | [`syl_elab`](crates/syl_elab) | TIR elaboration, cell expansion, driver checks, and HWIR construction |
| Backends | [`syl_emit`](crates/syl_emit), [`syl_sim`](crates/syl_sim) | HWIR-to-SystemVerilog emission and built-in hardware simulation |
| Session and queries | [`syl_session`](crates/syl_session), [`syl_query`](crates/syl_query) | Workspace loading, Salsa snapshots, and protocol-neutral editor queries |
| Applications | [`syl`](crates/syl), [`sylc`](crates/sylc), [`syl_lsp`](crates/syl_lsp) | Embedder facade, compiler CLI, and stdio LSP server |
| Fuzzing | [`syl_fuzz`](crates/syl_fuzz) | Private fuzz and smoke harness exercising parsing and semantic analysis |

Compilation flows from syntax through HIR, TIR, elaboration, and HWIR to SystemVerilog emission or built-in simulation. Each public crate README documents its allowed dependencies and public surface.

## Contributing and license

See [CONTRIBUTING.md](CONTRIBUTING.md) for contribution and commit scope rules. Syl is licensed under the Apache License, Version 2.0, as detailed in [LICENSE](LICENSE).
