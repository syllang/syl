# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]
## `syl_sim` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_sim-v0.1.0) - 2026-12-30

### Added

- *(bindings)* verify Syl designs from Python, Rust and Scala ([#202](https://github.com/syllang/syl/pull/202))
- *(scripts)* generate a task-based upgrade guide from package history ([#195](https://github.com/syllang/syl/pull/195))
- *(sylc)* reproduce the first failure from a saved test case ([#185](https://github.com/syllang/syl/pull/185))
- *(sylc)* export portable failing test cases ([#184](https://github.com/syllang/syl/pull/184))
- *(syl_session)* bind verified firmware images to project instances ([#183](https://github.com/syllang/syl/pull/183))
- *(syl_sema)* check payload and valid alignment through a fixed pipeline ([#105](https://github.com/syllang/syl/pull/105))
- *(syl_sema)* check state transitions and expose FSM graphs ([#104](https://github.com/syllang/syl/pull/104))
- *(examples)* transport typed payloads through cancellable elastic stages ([#103](https://github.com/syllang/syl/pull/103))
- *(examples)* add checked fixed-point arithmetic and a pipelined FIR ([#97](https://github.com/syllang/syl/pull/97))
- *(examples)* derive FIFO, RAM and pulse widths from capacity ([#96](https://github.com/syllang/syl/pull/96))
- *(examples)* run typed plans, score transactions and reduce failures ([#80](https://github.com/syllang/syl/pull/80))
- *(syl)* read selected four-state VCD histories and retain hardware bindings ([#69](https://github.com/syllang/syl/pull/69))
- *(sylc)* inspect source-linked hardware and export a versioned report ([#68](https://github.com/syllang/syl/pull/68))
- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(examples+syl_sim+syl_syntax)* [**breaking**] replace standard library 1.0 in-place with generic <T> streams, AsyncFifo, ByteMaskedRam, backpressured arbiters and buses ([#43](https://github.com/syllang/syl/pull/43))
- *(syl_sim+sylc+toolchain)* add Cranelift JIT and single-trace cost routing ([#40](https://github.com/syllang/syl/pull/40))
- *(syl_sim+api)* fuse single-clock cycles, compare wide words and vectorize families ([#39](https://github.com/syllang/syl/pull/39))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(syl_sim+sylc+toolchain)* productionize unified simulation backends, cost-model auto-router, CUDA cache, and VCD fault replay ([#37](https://github.com/syllang/syl/pull/37))
- *(language+sylc+toolchain)* add zero-alloc SoA CPU SIMD simulator and 2D Verilator benchmark ([#36](https://github.com/syllang/syl/pull/36))
- *(syl_sim+docs+toolchain)* add CUDA GPU simulation backend and RTX 2080 Ti 2D benchmark ([#35](https://github.com/syllang/syl/pull/35))
- *(language+cli+toolchain)* add native 4-state simulator, VCD tracer, and sylc sim CLI ([#33](https://github.com/syllang/syl/pull/33))
- *(language+cli+toolchain)* add concrete word-level syl_sim IR and SCC scheduling ([#32](https://github.com/syllang/syl/pull/32))

### Fixed

- *(syl_elab)* decode selected inout drives and preserve tri-state enables ([#133](https://github.com/syllang/syl/pull/133))
- *(sylc)* expand hierarchies iteratively and bound native specialization ([#114](https://github.com/syllang/syl/pull/114))
- *(syl_elab)* size signed literals before arithmetic and comparisons ([#100](https://github.com/syllang/syl/pull/100))
- *(sylc)* retain unknowns in sampled assertions and native replay ([#90](https://github.com/syllang/syl/pull/90))
- *(syl_elab)* preserve scoped registers and hardware updates across generates ([#65](https://github.com/syllang/syl/pull/65))
- *(syl_sema)* validate generic defaults and preserve hardware widths ([#56](https://github.com/syllang/syl/pull/56))
- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))

### Other

- *(syl)* refresh 0.1.0 changelogs and workspace dependencies ([#11](https://github.com/syllang/syl/pull/11))
- *(examples)* specify simulation limits, RTL and library contracts ([#145](https://github.com/syllang/syl/pull/145))
- *(sylc)* share streaming four-state waveform comparison ([#129](https://github.com/syllang/syl/pull/129))
- *(syl_elab)* share instance selection and identify replay sources ([#89](https://github.com/syllang/syl/pull/89))
- *(syl_elab)* share hardware specialization and source identity across tools ([#66](https://github.com/syllang/syl/pull/66))
- *(syl_sim+docs)* benchmark single-trace CPU backends against Verilator 5.052 ([#42](https://github.com/syllang/syl/pull/42))

## `syl_sim` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_sim-v0.1.0) - 2026-12-27

### Added

- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(examples+syl_sim+syl_syntax)* [**breaking**] replace standard library 1.0 in-place with generic <T> streams, AsyncFifo, ByteMaskedRam, backpressured arbiters and buses ([#43](https://github.com/syllang/syl/pull/43))
- *(syl_sim+sylc+toolchain)* add Cranelift JIT and single-trace cost routing ([#40](https://github.com/syllang/syl/pull/40))
- *(syl_sim+api)* fuse single-clock cycles, compare wide words and vectorize families ([#39](https://github.com/syllang/syl/pull/39))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(syl_sim+sylc+toolchain)* productionize unified simulation backends, cost-model auto-router, CUDA cache, and VCD fault replay ([#37](https://github.com/syllang/syl/pull/37))
- *(language+sylc+toolchain)* add zero-alloc SoA CPU SIMD simulator and 2D Verilator benchmark ([#36](https://github.com/syllang/syl/pull/36))
- *(syl_sim+docs+toolchain)* add CUDA GPU simulation backend and RTX 2080 Ti 2D benchmark ([#35](https://github.com/syllang/syl/pull/35))
- *(language+cli+toolchain)* add native 4-state simulator, VCD tracer, and sylc sim CLI ([#33](https://github.com/syllang/syl/pull/33))
- *(language+cli+toolchain)* add concrete word-level syl_sim IR and SCC scheduling ([#32](https://github.com/syllang/syl/pull/32))

### Fixed

- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))

### Other

- *(syl_sim+docs)* benchmark single-trace CPU backends against Verilator 5.052 ([#42](https://github.com/syllang/syl/pull/42))
