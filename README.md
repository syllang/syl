# Syl

Syl is a statically typed hardware description language that compiles to clean, synthesizable SystemVerilog and executes directly on a multi-tier native simulation engine. By combining width-checked types, directional interface views, and exhaustive driver verification with a Salsa-powered incremental compiler, Syl catches structural hardware bugs as you type—long before synthesis or external RTL simulation.

```syl
cell Increment(x: in UInt<8>, y: out UInt<8>) {
    y := x + 1
}
```

Every tool in the toolchain shares the same frontend and hardware intermediate representation (HWIR):

- **Typed hardware construction**: Parameterize generic `cell` modules with compile-time `const` functions, static `for` loops, and conditional elaboration while the compiler verifies bit widths, clock/reset domain bindings, interface directions, and disjoint bit-level drivers across hierarchy.
- **Incremental IDE & RTL traceability**: `sylc` and `syl_lsp` share an incremental Salsa query engine. Inspect signal drivers, consumers, path latency, clock domains, and CDC crossings in your editor, emit deterministic SystemVerilog with source maps, and trace waveform transitions directly back to the Syl expressions that drove them.
- **High-speed multi-tier simulation**: `syl_sim` spans four-state reference execution with VCD diffing, word-level SIMD tiles, Cranelift JIT compilation, on-demand CUDA batch kernels, and Clang-compiled fused C AOT kernels (`cpu-aot`). On a full 64-bit RV64GC Linux boot (`SystemCore` with Sv39 MMU, PMP, CLINT, UART, and 64 MiB DRAM), Syl's single-pass fused AOT kernel runs **2.51×–2.56× faster** than two-stage PGO-compiled Verilator 5.052 (`7.34–7.48 Mcycles/s` vs. `2.93 Mcycles/s`) with sub-second cold AOT compilation, a `< 24.5 KiB` hot instruction footprint, and 100% byte-for-byte trace equivalence ([benchmark report](docs/benchmarks/linux_full_boot_aot_verilator.md)).
- **Interactive & formal verification**: Drive live four-state simulations, inspect internal submodule registers, and prove safety properties inductively via SymbiYosys (`z3` / `yices-smt2`) from Python, Rust, or Scala using the [`syltest` verification SDKs](bindings/README.md), or run declarative JSON test plans with randomized handshakes, scoreboards, and functional coverage.

Visit [syllang.com](https://syllang.com) for the language guide, and consult the [upgrade guide](docs/upgrade.md) for CLI and compatibility notes matching this checkout.

## Quick start

Syl builds with Rust 1.88 or newer (`rustup`). The tour below runs from the repository root in a Unix shell using Cargo's default `target` directory and requires no external EDA tools.

We will elaborate, verify, simulate, trace, and emit SystemVerilog for [`examples/std/skid.syl`](examples/std/skid.syl), a two-entry elastic skid buffer that absorbs downstream backpressure without combinatorial ready paths while preserving FIFO ordering:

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

Here is how each step connects through the design flow:

1. **Pinning a concrete instance (`instance` & `check`)**: Saving `skid8.json` binds `SkidBuffer` with `T_WIDTH=8` once so `check`, `sim`, `trace`, and `emit` operate on the exact same 8-bit specialization.
2. **Plan-driven verification (`test`)**: [`skid_test.json`](examples/verification/skid_test.json) runs with deterministic seed `42` across seven rising clock edges. Its scoreboard confirms both payloads exit in order, its coverage bins record two stalled samples and two accepted transfers, and `--replay` exports the concrete 10-step stimulus sequence (including mid-cycle input transitions).
3. **Simulation & source-level waveform tracing (`sim` & `trace`)**: Replaying `skid.json` produces a four-state VCD (`skid.vcd`). Querying `std.skid.SkidBuffer.down.payload` with `sylc trace --changes` maps the VCD hierarchy back to Syl declarations, showing `00010001` arriving at tick `#4` and `00100010` at tick `#15`, with transfers occurring only on rising edges where both `valid` and `ready` are asserted.
4. **SystemVerilog & source-map emission (`emit`)**: Emitting against `skid8.json` writes specialized SystemVerilog (`skid.sv`) alongside a JSON [source map](crates/sylc/src/source_map.rs) (`skid.map.json`) linking generated RTL identifiers back to Syl spans. To emit a parameterized SystemVerilog template instead (defaulting `T_WIDTH` to `1`), pass `--top SkidBuffer` in place of `--instance target/tour/skid8.json`.

If you are working from an extracted release toolchain archive, run the self-contained onboarding exercise from the archive root:

```sh
python3 -I -B examples/onboarding/run.py --out-dir first-run
```

This offline walkthrough verifies the skid buffer, diagnoses and replays a seeded backpressure bug, and boots firmware on the five-stage RV32IM SoC.

## Verification SDKs & formal proofs

Beyond declarative JSON test plans, [`syltest`](bindings/README.md) lets you write reactive testbenches and formal properties in **Python**, **Rust**, or **Scala**. All three SDKs communicate with `sylc` over the shared JSON Lines [verification protocol](docs/verification-protocol.md), allowing tests to step clocks dynamically, branch on combinational or registered outputs, peek at read-only internal submodule registers (such as `buffered.head`), and invoke SMT-backed inductive proofs or bounded model checks.

Run any language suite directly from the repository root:

```sh
python3 -B scripts/test_bindings.py --python
python3 -B scripts/test_bindings.py --rust
python3 -B scripts/test_bindings.py --scala
```

Append `--formal` when SymbiYosys (`sby`), `yosys`, `yosys-smtbmc`, and `z3` (or `yices-smt2`) are on `PATH` to run the formal solver suites as well.

## Simulation engines & Linux AOT benchmark

`syl_sim` lowers elaborated designs once into a deterministic word-level representation (`SimDesign`) and routes workloads across purpose-built executors:

- **Four-state reference & VCD engine**: Models `0`, `1`, `X`, and `Z` resolution, tri-state `inout` nets, synchronous/asynchronous resets, external Rust models (`ExternModel`), hierarchical `1ns` VCD streaming, and clock- or time-aligned waveform comparison.
- **SIMD & Cranelift JIT**: `FastBatchCpuSimulator` and `FastFamilyProgram` pack 64-bit limbs across independent trajectories or identical sibling subtrees, while `JitProgram` and `JitStepper` compile single-trajectory combinational DAGs and register loops directly to native machine code via Cranelift.
- **CUDA batch acceleration**: Compiles multi-trajectory batch kernels on demand via `nvcc`, caching binaries across design digest, compiler version, and GPU target architecture.
- **Fused C AOT (`cpu-aot`)**: Combines `[BitOrigin; 64]` bit-level DFG optimization, bus-feedback slice isolation (`syl_ico`), multi-region closed-cone memoization, register self-hold gating, and single-pass request-response SSA fusion into a tight Clang-compiled batch kernel (`syl_run_v1`) mapped inside a `2 MiB` hugepage RX slab.

In [`cpu-lab/native-sim`](cpu-lab/native-sim) (`syl-linux-board`), booting full 64-bit RISC-V Linux on `SystemCore` to MMIO shutdown on an isolated AMD Ryzen 9 7950X core yields:

| Configuration | Simulated cycles | Verilator 5.052 PGO | Syl `cpu-aot` | Throughput (`Syl` vs. `Verilator`) | Speedup |
| --- | ---: | ---: | ---: | ---: | ---: |
| `CACHE=true` | 104,366,159 | 35.679 s | **14.213 s** | **7.34** vs. 2.93 Mcycles/s | **2.51×** |
| `CACHE=false` | 85,931,043 | 29.280 s | **11.481 s** | **7.48** vs. 2.93 Mcycles/s | **2.56×** |

Cold AOT compilation takes ~880 ms (versus ~85–92 s for two-stage Verilator PGO), fits `.text.hot` under `24.5 KiB` (reducing Zen 4 L1I misses by 47×–86×), and matches Verilator byte-for-byte across UART output, trap logs, and commit digests. See the [full Linux AOT benchmark analysis](docs/benchmarks/linux_full_boot_aot_verilator.md) for hardware PMU counters, ablation stages, and reproduction commands.

## Automation, structured diagnostics & package locking

Syl treats build tools, CI pipelines, and automated repair agents as first-class consumers of compiler metadata:

```sh
target/debug/sylc capabilities --json
target/debug/sylc explain E_MIDDLE_DUPLICATE_HARDWARE_DRIVER --json
python3 -I -B -O examples/agent/diagnose.py --sylc target/debug/sylc
```

- `sylc capabilities --json` advertises the supported subcommands, schema versions, and output formats of the binary.
- `sylc explain <CODE> --json` returns the root cause, concrete remediation guidance, and a minimal code example for any compiler diagnostic code.
- Passing `--diagnostics-format json` emits a versioned JSON diagnostic report on `stderr` cleanly separated from `stdout` artifacts, while `--machine` adds structured status envelopes for CLI argument errors as well.
- [`examples/agent/diagnose.py`](examples/agent/diagnose.py) demonstrates a self-contained deterministic repair loop (no external LLM service required) that locates a duplicate hardware driver via JSON diagnostics, patches a disposable workspace, re-runs tests, and validates the waveform and RTL source map.
- In workspaces with external dependencies, `sylc deps check --offline` verifies locked Git sources and IP digests against `syl.lock`; network fetches occur exclusively during explicit `sylc deps fetch` or `sylc deps update` invocations. See the [CLI guide](crates/sylc/README.md) for full subcommand reference.

## Standard library, examples & editor support

- **25-module standard library ([`examples/std`](examples/std/README.md))**: Ready-valid streams (`Stream<T>`), elastic skid and fall-through buffers, cancellable pipeline stages and elastic delays, priority and round-robin arbiters, `OneHotMux`, combinational/pulse helpers, AXI4, AXI4-Lite, and `SimpleBus` decoders/bridges, UART/SPI/I2C controllers, typed fixed-point arithmetic (`SFixed`/`UFixed`), synchronous and Gray-coded asynchronous FIFOs, CDC pulse/reset synchronizers, byte-masked RAMs, vendor boundary cells, and formal/simulation protocol contracts.
- **Reference designs**: Core language showcases ([`examples/mvp`](examples/mvp), [`examples/minimal_features.syl`](examples/minimal_features.syl)), `SimpleBus` control/status register blocks ([`examples/csr`](examples/csr)), fixed-point DSP pipelines ([`examples/dsp`](examples/dsp)), a single-ID AXI4 DMA engine ([`examples/dma`](examples/dma)), the lattice iCE40 [iCEBreaker serial logger](examples/boards/icebreaker), and a [five-stage RV32IM SoC](examples/rv32) (unprivileged user pipeline halting cleanly on traps).
- **Verification & conformance**: Declarative [verification plans](examples/verification), [formal property harnesses](examples/formal), [Python and RTL reference models](examples/models), and the stage-partitioned [compiler conformance suite](conformance/README.md).
- **LSP & VS Code integration**: Build the language server with `cargo build --locked -p syl_lsp` to serve any LSP editor over `stdio`. The [VS Code extension](editors/vscode/README.md) adds hardware cone/latency explorer views, clock-domain and CDC inspection, source-map jumping between `.syl` and `.sv`, and simulation-verified quick fixes.
- **Quality & hardware gates**: [`scripts/quality_gate.sh`](scripts/quality_gate.sh) runs formatting, Clippy, workspace unit/integration tests, parser fuzz smoke, example checks, Verilator smoke tests, documentation Syl snippet checks, and public API checks (requiring Rust, Python 3, Bash, `ripgrep`, Verilator, GNU Make, and a C++ compiler). [`scripts/hardware_gate.py`](scripts/hardware_gate.py) runs extended EDA synthesis, formal verification, equivalence, and place-and-route suites matching [`.github/workflows/hardware.yml`](.github/workflows/hardware.yml) (Yosys, Icarus Verilog, SymbiYosys, SMT solvers, `nextpnr`, and LLVM).

## Workspace architecture

The Cargo workspace comprises **17 crates** arranged in a strict, acyclic, one-way dependency graph from zero-dependency foundation primitives up to CLI, IDE, and full-system simulation binaries. Compilation flows cleanly from lossless CST/AST (`syl_syntax`) through HIR (`syl_hir`), typed IR (`syl_sema`), elaboration (`syl_elab`), and backend-neutral HWIR (`syl_hw`) into either SystemVerilog emission (`syl_emit`) or native simulation (`syl_sim`).

| Layer | Crates | Responsibility |
| --- | --- | --- |
| Foundation | [`syl_span`](crates/syl_span), [`syl_sv_names`](crates/syl_sv_names) | Source spans, line/column coordinates, structured diagnostics, and SystemVerilog identifier sanitization rules |
| Syntax | [`syl_syntax`](crates/syl_syntax) | Lexer, resilient error-recovering parser, and lossless CST/AST |
| HIR & CSR | [`syl_hir`](crates/syl_hir), [`syl_csr`](crates/syl_csr) | Stable HIR arena IDs and `SimpleBus` control/status register-map definitions |
| Semantics & HWIR | [`syl_sema`](crates/syl_sema), [`syl_hw`](crates/syl_hw) | Name resolution, type/capability checking, `const` evaluation, TIR, and backend-neutral parametric HWIR |
| Elaboration | [`syl_elab`](crates/syl_elab) | Parametric TIR elaboration, cell hierarchy expansion, bit-level driver checking, and HWIR construction |
| Backends | [`syl_emit`](crates/syl_emit), [`syl_sim`](crates/syl_sim) | HWIR-to-SystemVerilog emission and multi-tier hardware simulation (4-state, SIMD, Cranelift JIT, CUDA, C AOT) |
| Session & Queries | [`syl_session`](crates/syl_session), [`syl_query`](crates/syl_query) | Workspace loading, incremental Salsa snapshots, and protocol-neutral IDE & hardware graph queries |
| Applications | [`syl`](crates/syl), [`sylc`](crates/sylc), [`syl_lsp`](crates/syl_lsp) | Public embedder facade, compiler/verification CLI, and `stdio` Language Server Protocol binary |
| System Benchmarks & Fuzzing | [`syl-linux-board`](cpu-lab/native-sim), [`syl_fuzz`](crates/syl_fuzz) | In-process RV64GC Linux board simulator (`cpu-lab/native-sim`) and parser/sema fuzzing & doc-snippet harness |

Every crate under `crates/` documents its exact allowed dependencies, forbidden dependencies, and public surface contract in its crate `README.md`, enforced continuously by architecture integration tests.

## Contributing & license

See [CONTRIBUTING.md](CONTRIBUTING.md) for development workflow, test layout rules, commit scope policy, and quality gates. Syl is licensed under the Apache License, Version 2.0 ([LICENSE](LICENSE)).
