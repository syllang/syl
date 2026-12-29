# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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
