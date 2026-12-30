# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

See the [simulator changelog](crates/syl_sim/CHANGELOG.md) for `syl_sim`.

## [Unreleased]
## `sylc` - [0.1.0](https://github.com/syllang/syl/releases/tag/sylc-v0.1.0) - 2026-12-30

### Added

- *(bindings)* verify Syl designs from Python, Rust and Scala ([#202](https://github.com/syllang/syl/pull/202))
- *(syl_session)* ship a reproducible first run and compare matched workloads ([#196](https://github.com/syllang/syl/pull/196))
- *(sylc)* generate signed register codecs and typed wiring ([#194](https://github.com/syllang/syl/pull/194))
- *(syl_sema)* allow explicit open outputs on placed cells ([#193](https://github.com/syllang/syl/pull/193))
- *(examples)* share registered stream maps in the DMA pixel pipeline ([#192](https://github.com/syllang/syl/pull/192))
- *(examples)* observe AXI traffic and serial logger replies through read-only taps ([#191](https://github.com/syllang/syl/pull/191))
- *(sylc)* preview and verify a redundant drive removal ([#190](https://github.com/syllang/syl/pull/190))
- *(sylc)* expose machine-readable usage errors and native test verdicts ([#189](https://github.com/syllang/syl/pull/189))
- *(syl_session)* page signal choices and direct connections ([#188](https://github.com/syllang/syl/pull/188))
- *(syl_session)* focus inspection on a single hardware signal ([#187](https://github.com/syllang/syl/pull/187))
- *(sylc)* link recorded failures to native and RTL waveform evidence ([#186](https://github.com/syllang/syl/pull/186))
- *(sylc)* reproduce the first failure from a saved test case ([#185](https://github.com/syllang/syl/pull/185))
- *(sylc)* export portable failing test cases ([#184](https://github.com/syllang/syl/pull/184))
- *(syl_session)* bind verified firmware images to project instances ([#183](https://github.com/syllang/syl/pull/183))
- *(sylc)* emit and synthesize a selected top with consistent interface widths ([#179](https://github.com/syllang/syl/pull/179))
- *(syl_session)* export and verify portable hardware instances ([#177](https://github.com/syllang/syl/pull/177))
- *(syl_sema)* preserve signed and unsigned constant words past 64 bits ([#175](https://github.com/syllang/syl/pull/175))
- *(examples)* verify an offline repair from diagnostics to RTL ([#138](https://github.com/syllang/syl/pull/138))
- *(sylc)* explain diagnostic codes with executable examples ([#137](https://github.com/syllang/syl/pull/137))
- *(sylc)* expose CLI discovery and machine output contracts ([#136](https://github.com/syllang/syl/pull/136))
- *(examples)* add stall-safe SPI and open-drain I2C controllers ([#54](https://github.com/syllang/syl/pull/54))
- *(examples)* control the DMA through generated registers and a Rust client ([#120](https://github.com/syllang/syl/pull/120))
- *(examples)* build a burst DMA engine with a signed pixel pipeline ([#119](https://github.com/syllang/syl/pull/119))
- *(examples)* bridge buffered AXI4-Lite transactions and verify channel ordering ([#118](https://github.com/syllang/syl/pull/118))
- *(sylc)* add explicit dependency commands and protect locked project inputs ([#112](https://github.com/syllang/syl/pull/112))
- *(sylc)* generate a SimpleBus peripheral and firmware interfaces with sylc csr ([#107](https://github.com/syllang/syl/pull/107))
- *(syl_sema)* check payload and valid alignment through a fixed pipeline ([#105](https://github.com/syllang/syl/pull/105))
- *(syl_sema)* check state transitions and expose FSM graphs ([#104](https://github.com/syllang/syl/pull/104))
- *(examples)* add checked fixed-point arithmetic and a pipelined FIR ([#97](https://github.com/syllang/syl/pull/97))
- *(syl_sema)* select cell defaults before required domain arguments ([#95](https://github.com/syllang/syl/pull/95))
- *(sylc)* exercise Rust, Python and independent Icarus models ([#86](https://github.com/syllang/syl/pull/86))
- *(sylc)* compare simulations with explicit external and reference models ([#84](https://github.com/syllang/syl/pull/84))
- *(sylc)* check solver evidence and reproduce a Stream fault in Icarus ([#83](https://github.com/syllang/syl/pull/83))
- *(sylc)* prove, cover and replay concrete designs with SymbiYosys ([#82](https://github.com/syllang/syl/pull/82))
- *(sylc)* run native verification plans and export replay waveforms ([#81](https://github.com/syllang/syl/pull/81))
- *(examples)* check stream, FIFO, arbiter and AXI4-Lite contracts ([#78](https://github.com/syllang/syl/pull/78))
- *(syl_sema)* attach read-only observers to connected interface views ([#76](https://github.com/syllang/syl/pull/76))
- *(syl_elab)* format typed monitor payloads with their declared layout ([#75](https://github.com/syllang/syl/pull/75))
- *(sylc)* trace mismatches to Syl and generated RTL ([#71](https://github.com/syllang/syl/pull/71))
- *(sylc)* query VCDs and compare settled samples by time or clock edge ([#70](https://github.com/syllang/syl/pull/70))
- *(sylc)* inspect source-linked hardware and export a versioned report ([#68](https://github.com/syllang/syl/pull/68))
- *(sylc)* constrain iCE40 designs and report routed timing ([#62](https://github.com/syllang/syl/pull/62))
- *(syl_hw)* build checked RTL bundles and compare synthesis reports ([#61](https://github.com/syllang/syl/pull/61))
- *(sylc)* import checked SystemVerilog interfaces and adapters ([#60](https://github.com/syllang/syl/pull/60))
- *(syl_emit)* map generated RTL to stable source locations ([#58](https://github.com/syllang/syl/pull/58))
- *(syl_emit)* emit a selected top and its transitive implementation files ([#57](https://github.com/syllang/syl/pull/57))
- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(examples+syl_sim+syl_syntax)* [**breaking**] replace standard library 1.0 in-place with generic <T> streams, AsyncFifo, ByteMaskedRam, backpressured arbiters and buses ([#43](https://github.com/syllang/syl/pull/43))
- *(syl_sim+sylc+toolchain)* add Cranelift JIT and single-trace cost routing ([#40](https://github.com/syllang/syl/pull/40))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(syl_sim+sylc+toolchain)* productionize unified simulation backends, cost-model auto-router, CUDA cache, and VCD fault replay ([#37](https://github.com/syllang/syl/pull/37))
- *(language+sylc+toolchain)* add zero-alloc SoA CPU SIMD simulator and 2D Verilator benchmark ([#36](https://github.com/syllang/syl/pull/36))
- *(language+cli+toolchain)* add native 4-state simulator, VCD tracer, and sylc sim CLI ([#33](https://github.com/syllang/syl/pull/33))
- *(language+cli+toolchain)* add concrete word-level syl_sim IR and SCC scheduling ([#32](https://github.com/syllang/syl/pull/32))
- *(examples+tests+scripts)* add std CDC, RAM, and FIFO components with Verilator simulation ([#31](https://github.com/syllang/syl/pull/31))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(language+cli+toolchain)* disambiguate cross-module hardware names and emit multi-file SV ([#26](https://github.com/syllang/syl/pull/26))
- *(examples+scripts+sylc)* add std pulse/skid/arbiter components and Verilator sim harness ([#24](https://github.com/syllang/syl/pull/24))
- *(cli+ide+toolchain)* add syl.toml manifest, opaque summary loading, and sylc CLI upgrade ([#22](https://github.com/syllang/syl/pull/22))
- *(conformance+project+sylc)* expand conformance suite, README, and Verilator simulation ([#21](https://github.com/syllang/syl/pull/21))
- *(syl_elab+sylc)* lower clocked assert statements
- *(syl_sema+syl_syntax+sylc)* lower runtime error stmt to sv error
- *(frontend+backend+sylc)* lower clocked assert statements
- *(syl_elab+syl_sema+sylc)* lower runtime error statements to SystemVerilog $error
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(sylc)* report instance diagnostics before running plans ([#201](https://github.com/syllang/syl/pull/201))
- *(syl_elab)* check closed subtraction in fixed read indices ([#199](https://github.com/syllang/syl/pull/199))
- *(syl_elab)* detect overlapping guarded drivers across loop iterations ([#181](https://github.com/syllang/syl/pull/181))
- *(syl_elab)* prove endpoint guards for adjacent array reads ([#180](https://github.com/syllang/syl/pull/180))
- *(syl_elab)* preserve instance bounds across bit-zero reads ([#178](https://github.com/syllang/syl/pull/178))
- *(syl_elab)* isolate unrolled scopes and verify replicated field order ([#173](https://github.com/syllang/syl/pull/173))
- *(syl_elab)* prove complementary field drivers over matching lanes ([#172](https://github.com/syllang/syl/pull/172))
- *(syl_elab)* retain packed field layouts and check each array dimension ([#171](https://github.com/syllang/syl/pull/171))
- *(syl_elab)* follow comparison intervals through generated hierarchies ([#170](https://github.com/syllang/syl/pull/170))
- *(syl_elab)* keep unresolved instance bounds visible before RTL emission ([#169](https://github.com/syllang/syl/pull/169))
- *(syl_sema)* preserve signed and natural values through constant evaluation ([#165](https://github.com/syllang/syl/pull/165))
- *(syl_elab)* check generated accesses in active parameterized branches and loops ([#162](https://github.com/syllang/syl/pull/162))
- *(syl_elab)* follow array reads and writes through concrete parent bindings ([#161](https://github.com/syllang/syl/pull/161))
- *(syl_sema)* order constant dependencies and lower aliases iteratively ([#159](https://github.com/syllang/syl/pull/159))
- *(syl_elab)* recheck indexed reads when a concrete child gets narrower ([#155](https://github.com/syllang/syl/pull/155))
- *(syl_elab)* prove shifted delay lines and nonlinear array coverage ([#154](https://github.com/syllang/syl/pull/154))
- *(syl_elab)* combine guarded whole and per-lane drivers safely ([#153](https://github.com/syllang/syl/pull/153))
- *(syl_sema)* reject missing arguments without capturing caller signals ([#152](https://github.com/syllang/syl/pull/152))
- *(syl_sema)* validate constant calls and share argument ordering ([#151](https://github.com/syllang/syl/pull/151))
- *(sylc)* select actual parameters before Yosys elaborates guarded defaults ([#150](https://github.com/syllang/syl/pull/150))
- *(syl_sema)* check view declarations and preserve partial interfaces ([#149](https://github.com/syllang/syl/pull/149))
- *(syl_sema)* check aggregate field sets and preserve their source ranges ([#148](https://github.com/syllang/syl/pull/148))
- *(syl_sema)* diagnose missing inputs before emitting a floating instance ([#147](https://github.com/syllang/syl/pull/147))
- *(sylc)* verify declared vendor IP against the consuming project lock ([#141](https://github.com/syllang/syl/pull/141))
- *(sylc)* keep default formal jobs out of starter repositories ([#140](https://github.com/syllang/syl/pull/140))
- *(sylc)* preserve trusted HTTPS roots and caller-relative Git paths ([#135](https://github.com/syllang/syl/pull/135))
- *(syl_elab)* decode selected inout drives and preserve tri-state enables ([#133](https://github.com/syllang/syl/pull/133))
- *(syl_elab)* retain high bits in intermediate dimensions and size final values ([#132](https://github.com/syllang/syl/pull/132))
- *(syl_elab)* keep projections through selects and validate memory word reads ([#128](https://github.com/syllang/syl/pull/128))
- *(syl_sema)* preserve array lengths at package and synthesis boundaries ([#127](https://github.com/syllang/syl/pull/127))
- *(syl_sema)* preserve natural parameter widths and bound static expansion ([#117](https://github.com/syllang/syl/pull/117))
- *(syl_elab)* validate nested selections against the selected element width ([#116](https://github.com/syllang/syl/pull/116))
- *(sylc)* expand hierarchies iteratively and bound native specialization ([#114](https://github.com/syllang/syl/pull/114))
- *(syl_session)* bind nested package paths and protect IP during CSR generation ([#113](https://github.com/syllang/syl/pull/113))
- *(syl_sema)* retain packed values and validate specialized dimensions ([#102](https://github.com/syllang/syl/pull/102))
- *(syl_sema)* check concrete loop guards and capture mutable arguments ([#101](https://github.com/syllang/syl/pull/101))
- *(syl_elab)* size signed literals before arithmetic and comparisons ([#100](https://github.com/syllang/syl/pull/100))
- *(syl_session)* check specialized hardware guards and track their dependencies ([#99](https://github.com/syllang/syl/pull/99))
- *(syl_sema)* retain caller-bound dimensions through packed layouts ([#98](https://github.com/syllang/syl/pull/98))
- *(sylc)* preserve temporary paths across Yosys and Verilator ([#94](https://github.com/syllang/syl/pull/94))
- *(sylc)* retain unknowns in sampled assertions and native replay ([#90](https://github.com/syllang/syl/pull/90))
- *(sylc)* [**breaking**] reject ambiguous and lossy stimulus before starting simulation ([#85](https://github.com/syllang/syl/pull/85))
- *(examples)* prevent data loss on cancellation and check pipeline timing ([#79](https://github.com/syllang/syl/pull/79))
- *(syl_elab)* preserve nested field offsets and reject nonexistent lanes ([#77](https://github.com/syllang/syl/pull/77))
- *(syl_syntax)* handle contextual package names and anonymous Verilator nodes ([#74](https://github.com/syllang/syl/pull/74))
- *(syl_session)* bound graph queries and preserve nested stream identities ([#73](https://github.com/syllang/syl/pull/73))
- *(sylc)* finish new bundle files before replacing existing outputs ([#64](https://github.com/syllang/syl/pull/64))
- *(syl_sema)* validate generic defaults and preserve hardware widths ([#56](https://github.com/syllang/syl/pull/56))
- *(syl_hw)* protect firmware images and report failed output writes ([#53](https://github.com/syllang/syl/pull/53))
- *(syl_sema)* preserve interface directions across arrays of endpoints ([#49](https://github.com/syllang/syl/pull/49))
- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))
- *(frontend+sylc)* avoid capturing user-defined error calls
- *(syl_elab+sylc)* lower symbolic const fn conditions
- *(syl_sema+sylc)* satisfy post-rebase review gates

### Other

- *(sylc)* cross-check generated pin selections against independent instances ([#168](https://github.com/syllang/syl/pull/168))
- *(syl_session)* explain project discovery, hardware queries and verified workflows ([#144](https://github.com/syllang/syl/pull/144))
- *(sylc)* defer arguments for unselected CLI commands ([#142](https://github.com/syllang/syl/pull/142))
- *(sylc)* share isolated compiler launches across inspection and workflow checks ([#139](https://github.com/syllang/syl/pull/139))
- *(sylc)* share streaming four-state waveform comparison ([#129](https://github.com/syllang/syl/pull/129))
- *(sylc)* share strict JSON and file identities across tool inputs ([#115](https://github.com/syllang/syl/pull/115))
- *(sylc)* check dependency contracts for every workspace member and split CLI suites ([#108](https://github.com/syllang/syl/pull/108))
- *(sylc)* check architecture contracts using Cargo package identities ([#92](https://github.com/syllang/syl/pull/92))
- *(sylc)* corroborate replay with source-linked RTL traces and extern ports ([#91](https://github.com/syllang/syl/pull/91))
- *(syl_elab)* share instance selection and identify replay sources ([#89](https://github.com/syllang/syl/pull/89))
- *(sylc)* follow a stalled transaction through plans, proof, waveforms and a model ([#87](https://github.com/syllang/syl/pull/87))
- *(syl_emit)* share SystemVerilog names and prevent generated collisions ([#59](https://github.com/syllang/syl/pull/59))
- *(syl_elab)* unify elaboration stages and scope hardware fact collection ([#50](https://github.com/syllang/syl/pull/50))
- *(sylc)* separate CLI dispatch and share checked output handling ([#48](https://github.com/syllang/syl/pull/48))
- *(examples+syl_emit+sylc)* add 4-shape synthesizable simulation benchmark workloads ([#34](https://github.com/syllang/syl/pull/34))
- *(docs+syl_session+sylc)* share parsed snapshots and measure workspace scaling ([#23](https://github.com/syllang/syl/pull/23))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(syl_sema)* derive getset accessors for semantic fact aggregates ([#18](https://github.com/syllang/syl/pull/18))
- *(syl_sema)* [**breaking**] drop empty SemanticCompiler entrypoint
- *(sylc)* split regression capability cases
- *(sylc)* align builtin fixture names
- *(sylc)* sync lowercase builtin regression fixtures
- *(sylc)* sync lowercase builtin regression fixtures
- *(sylc)* cover struct const aggregate field elaboration
- *(api+syl_elab+sylc)* align public api surface
- *(conformance+syl_elab+sylc)* align builtin fixture names
## `syl_lsp` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_lsp-v0.1.0) - 2026-12-30

### Added

- *(sylc)* preview and verify a redundant drive removal ([#190](https://github.com/syllang/syl/pull/190))
- *(syl_session)* page signal choices and direct connections ([#188](https://github.com/syllang/syl/pull/188))
- *(syl_session)* focus inspection on a single hardware signal ([#187](https://github.com/syllang/syl/pull/187))
- *(syl_lsp)* build and verify an offline Syl toolchain and VSIX ([#52](https://github.com/syllang/syl/pull/52))
- *(syl_lsp)* complete aliased imports and recover after dependency changes ([#111](https://github.com/syllang/syl/pull/111))
- *(syl_lsp)* expose the inspection service and verify callable signatures ([#93](https://github.com/syllang/syl/pull/93))
- *(syl_lsp)* inspect live hardware and navigate source-linked waveforms ([#72](https://github.com/syllang/syl/pull/72))
- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(syl_sema+ide+api)* add references, rename, workspace symbols, inlay hints, semantic tokens, and signature help ([#29](https://github.com/syllang/syl/pull/29))
- *(ide+toolchain)* add LSP manifest reload, incremental sync, and background DRC ([#28](https://github.com/syllang/syl/pull/28))
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(syl_query)* jump to type references and invalidate stale hardware views ([#109](https://github.com/syllang/syl/pull/109))

### Other

- *(syl_lsp)* reuse hardware queries within a snapshot and support standalone help ([#130](https://github.com/syllang/syl/pull/130))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
## `syl_csr` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_csr-v0.1.0) - 2026-12-30

### Added

- *(sylc)* generate signed register codecs and typed wiring ([#194](https://github.com/syllang/syl/pull/194))
- *(sylc)* generate a SimpleBus peripheral and firmware interfaces with sylc csr ([#107](https://github.com/syllang/syl/pull/107))
- *(syl)* generate hardware and software from a register map ([#106](https://github.com/syllang/syl/pull/106))
## `syl` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl-v0.1.0) - 2026-12-30

### Added

- *(language+cli+toolchain)* disambiguate cross-module hardware names and emit multi-file SV ([#26](https://github.com/syllang/syl/pull/26))
- *(cli+ide+toolchain)* add syl.toml manifest, opaque summary loading, and sylc CLI upgrade ([#22](https://github.com/syllang/syl/pull/22))
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))
## `syl_query` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_query-v0.1.0) - 2026-12-30

### Added

- *(syl_lsp)* complete aliased imports and recover after dependency changes ([#111](https://github.com/syllang/syl/pull/111))
- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(syl_sema+ide+api)* add references, rename, workspace symbols, inlay hints, semantic tokens, and signature help ([#29](https://github.com/syllang/syl/pull/29))
- *(ide+toolchain)* add LSP manifest reload, incremental sync, and background DRC ([#28](https://github.com/syllang/syl/pull/28))
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(syl_query)* jump to type references and invalidate stale hardware views ([#109](https://github.com/syllang/syl/pull/109))

### Other

- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(syl_syntax)* split Parser methods by concern ([#14](https://github.com/syllang/syl/pull/14))
- *(frontend+backend+ide)* expand pipeline public type rustdoc
## `syl_session` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_session-v0.1.0) - 2026-12-30

### Added

- *(syl_session)* ship a reproducible first run and compare matched workloads ([#196](https://github.com/syllang/syl/pull/196))
- *(sylc)* preview and verify a redundant drive removal ([#190](https://github.com/syllang/syl/pull/190))
- *(syl_session)* page signal choices and direct connections ([#188](https://github.com/syllang/syl/pull/188))
- *(syl_session)* focus inspection on a single hardware signal ([#187](https://github.com/syllang/syl/pull/187))
- *(syl_session)* bind verified firmware images to project instances ([#183](https://github.com/syllang/syl/pull/183))
- *(sylc)* emit and synthesize a selected top with consistent interface widths ([#179](https://github.com/syllang/syl/pull/179))
- *(syl_session)* export and verify portable hardware instances ([#177](https://github.com/syllang/syl/pull/177))
- *(syl_session)* resolve and lock versioned packages and IP offline ([#110](https://github.com/syllang/syl/pull/110))
- *(syl_sema)* attach read-only observers to connected interface views ([#76](https://github.com/syllang/syl/pull/76))
- *(syl_lsp)* inspect live hardware and navigate source-linked waveforms ([#72](https://github.com/syllang/syl/pull/72))
- *(sylc)* inspect source-linked hardware and export a versioned report ([#68](https://github.com/syllang/syl/pull/68))
- *(syl_session)* index clocks, drivers and bounded paths by instance ([#67](https://github.com/syllang/syl/pull/67))
- *(syl_emit)* map generated RTL to stable source locations ([#58](https://github.com/syllang/syl/pull/58))
- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(ide+toolchain)* add LSP manifest reload, incremental sync, and background DRC ([#28](https://github.com/syllang/syl/pull/28))
- *(language+cli+toolchain)* disambiguate cross-module hardware names and emit multi-file SV ([#26](https://github.com/syllang/syl/pull/26))
- *(frontend+ide+toolchain)* complete fn/map type checks, cycle diagnostics, and duplicate module errors ([#25](https://github.com/syllang/syl/pull/25))
- *(cli+ide+toolchain)* add syl.toml manifest, opaque summary loading, and sylc CLI upgrade ([#22](https://github.com/syllang/syl/pull/22))
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(syl_sema)* preserve signed and natural values through constant evaluation ([#165](https://github.com/syllang/syl/pull/165))
- *(syl_session)* bind nested package paths and protect IP during CSR generation ([#113](https://github.com/syllang/syl/pull/113))
- *(syl_sema)* check concrete loop guards and capture mutable arguments ([#101](https://github.com/syllang/syl/pull/101))
- *(syl_session)* check specialized hardware guards and track their dependencies ([#99](https://github.com/syllang/syl/pull/99))
- *(syl_session)* bound graph queries and preserve nested stream identities ([#73](https://github.com/syllang/syl/pull/73))
- *(syl_sema)* validate generic defaults and preserve hardware widths ([#56](https://github.com/syllang/syl/pull/56))
- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))

### Other

- *(syl_session)* reuse constant alias analysis and package names ([#164](https://github.com/syllang/syl/pull/164))
- *(syl_session)* separate owner result aggregation from dependency discovery ([#163](https://github.com/syllang/syl/pull/163))
- *(syl_session)* explain project discovery, hardware queries and verified workflows ([#144](https://github.com/syllang/syl/pull/144))
- *(syl_elab)* share hardware specialization and source identity across tools ([#66](https://github.com/syllang/syl/pull/66))
- *(docs+syl_session+sylc)* share parsed snapshots and measure workspace scaling ([#23](https://github.com/syllang/syl/pull/23))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(frontend+backend+ide)* expand pipeline public type rustdoc
- *(syl_sema)* [**breaking**] drop empty SemanticCompiler entrypoint
## `syl_elab` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_elab-v0.1.0) - 2026-12-30

### Added

- *(syl_sema)* allow explicit open outputs on placed cells ([#193](https://github.com/syllang/syl/pull/193))
- *(examples)* share registered stream maps in the DMA pixel pipeline ([#192](https://github.com/syllang/syl/pull/192))
- *(sylc)* emit and synthesize a selected top with consistent interface widths ([#179](https://github.com/syllang/syl/pull/179))
- *(syl_session)* export and verify portable hardware instances ([#177](https://github.com/syllang/syl/pull/177))
- *(syl_sema)* preserve signed and unsigned constant words past 64 bits ([#175](https://github.com/syllang/syl/pull/175))
- *(syl_sema)* select cell defaults before required domain arguments ([#95](https://github.com/syllang/syl/pull/95))
- *(syl_sema)* attach read-only observers to connected interface views ([#76](https://github.com/syllang/syl/pull/76))
- *(syl_elab)* format typed monitor payloads with their declared layout ([#75](https://github.com/syllang/syl/pull/75))
- *(sylc)* inspect source-linked hardware and export a versioned report ([#68](https://github.com/syllang/syl/pull/68))
- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(language+cli+toolchain)* add native 4-state simulator, VCD tracer, and sylc sim CLI ([#33](https://github.com/syllang/syl/pull/33))
- *(language+cli+toolchain)* add concrete word-level syl_sim IR and SCC scheduling ([#32](https://github.com/syllang/syl/pull/32))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(language+cli+toolchain)* disambiguate cross-module hardware names and emit multi-file SV ([#26](https://github.com/syllang/syl/pull/26))
- *(frontend+ide+toolchain)* complete fn/map type checks, cycle diagnostics, and duplicate module errors ([#25](https://github.com/syllang/syl/pull/25))
- *(syl_elab+sylc)* lower clocked assert statements
- *(syl_elab+syl_sema)* close deterministic elaboration numbering
- *(syl_elab+syl_sema)* close mutable elaboration local loop
- *(frontend+backend+sylc)* lower clocked assert statements
- *(syl_elab+syl_sema+sylc)* lower runtime error statements to SystemVerilog $error
- *(frontend)* implement structured const software structs
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(syl_elab)* check closed subtraction in fixed read indices ([#199](https://github.com/syllang/syl/pull/199))
- *(syl_elab)* detect overlapping guarded drivers across loop iterations ([#181](https://github.com/syllang/syl/pull/181))
- *(syl_elab)* prove endpoint guards for adjacent array reads ([#180](https://github.com/syllang/syl/pull/180))
- *(syl_elab)* preserve instance bounds across bit-zero reads ([#178](https://github.com/syllang/syl/pull/178))
- *(syl_elab)* isolate unrolled scopes and verify replicated field order ([#173](https://github.com/syllang/syl/pull/173))
- *(syl_elab)* prove complementary field drivers over matching lanes ([#172](https://github.com/syllang/syl/pull/172))
- *(syl_elab)* retain packed field layouts and check each array dimension ([#171](https://github.com/syllang/syl/pull/171))
- *(syl_elab)* follow comparison intervals through generated hierarchies ([#170](https://github.com/syllang/syl/pull/170))
- *(syl_elab)* keep unresolved instance bounds visible before RTL emission ([#169](https://github.com/syllang/syl/pull/169))
- *(syl_sema)* preserve signed and natural values through constant evaluation ([#165](https://github.com/syllang/syl/pull/165))
- *(syl_elab)* check generated accesses in active parameterized branches and loops ([#162](https://github.com/syllang/syl/pull/162))
- *(syl_elab)* follow array reads and writes through concrete parent bindings ([#161](https://github.com/syllang/syl/pull/161))
- *(syl_sema)* order constant dependencies and lower aliases iteratively ([#159](https://github.com/syllang/syl/pull/159))
- *(syl_elab)* recheck indexed reads when a concrete child gets narrower ([#155](https://github.com/syllang/syl/pull/155))
- *(syl_elab)* prove shifted delay lines and nonlinear array coverage ([#154](https://github.com/syllang/syl/pull/154))
- *(syl_elab)* combine guarded whole and per-lane drivers safely ([#153](https://github.com/syllang/syl/pull/153))
- *(syl_sema)* validate constant calls and share argument ordering ([#151](https://github.com/syllang/syl/pull/151))
- *(syl_elab)* decode selected inout drives and preserve tri-state enables ([#133](https://github.com/syllang/syl/pull/133))
- *(syl_elab)* retain high bits in intermediate dimensions and size final values ([#132](https://github.com/syllang/syl/pull/132))
- *(syl_elab)* keep projections through selects and validate memory word reads ([#128](https://github.com/syllang/syl/pull/128))
- *(syl_sema)* preserve array lengths at package and synthesis boundaries ([#127](https://github.com/syllang/syl/pull/127))
- *(syl_sema)* preserve natural parameter widths and bound static expansion ([#117](https://github.com/syllang/syl/pull/117))
- *(syl_elab)* validate nested selections against the selected element width ([#116](https://github.com/syllang/syl/pull/116))
- *(syl_sema)* retain packed values and validate specialized dimensions ([#102](https://github.com/syllang/syl/pull/102))
- *(syl_sema)* check concrete loop guards and capture mutable arguments ([#101](https://github.com/syllang/syl/pull/101))
- *(syl_elab)* size signed literals before arithmetic and comparisons ([#100](https://github.com/syllang/syl/pull/100))
- *(syl_session)* check specialized hardware guards and track their dependencies ([#99](https://github.com/syllang/syl/pull/99))
- *(syl_sema)* retain caller-bound dimensions through packed layouts ([#98](https://github.com/syllang/syl/pull/98))
- *(syl_elab)* distinguish covered dynamic reads from raw memory handles ([#88](https://github.com/syllang/syl/pull/88))
- *(syl_elab)* preserve nested field offsets and reject nonexistent lanes ([#77](https://github.com/syllang/syl/pull/77))
- *(syl_session)* bound graph queries and preserve nested stream identities ([#73](https://github.com/syllang/syl/pull/73))
- *(syl_elab)* preserve scoped registers and hardware updates across generates ([#65](https://github.com/syllang/syl/pull/65))
- *(syl_sema)* validate generic defaults and preserve hardware widths ([#56](https://github.com/syllang/syl/pull/56))
- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))
- *(syl_elab)* drop stale assertion helper imports
- *(syl_elab)* drop stale TirType import after replay
- *(syl_elab)* finalize rfc-007 rebase repair
- *(syl_elab)* unblock rfc-007 clippy rebase
- *(frontend+sylc)* avoid capturing user-defined error calls
- *(syl_elab)* restrict numbering summary concretization
- *(syl_elab+sylc)* lower symbolic const fn conditions
- *(syl_elab)* preserve symbolic software struct merges
- *(syl_elab)* materialize struct locals for const eval
- *(syl_syntax+syl_sema+syl_elab)* close typed mutable struct locals and parser shadowing
- *(syl_elab)* preserve mutable local value semantics through control flow
- *(syl_elab+syl_sema)* close mutable local state propagation and field assign
- *(syl_syntax+syl_sema+syl_elab)* restore mutable local elaboration candidate
- *(syl_elab)* split statement assert helpers
- *(syl_elab+syl_hir+syl_sema)* resolve struct const defs by visible owner
- *(syl_elab+syl_sema+examples)* complete lowercase builtin type migration

### Other

- *(syl_session)* reuse constant alias analysis and package names ([#164](https://github.com/syllang/syl/pull/164))
- *(.github)* check minimum Rust and borrowed compiler callbacks ([#134](https://github.com/syllang/syl/pull/134))
- *(syl_elab)* share hardware specialization and source identity across tools ([#66](https://github.com/syllang/syl/pull/66))
- *(syl_emit)* share SystemVerilog names and prevent generated collisions ([#59](https://github.com/syllang/syl/pull/59))
- *(syl_elab)* unify elaboration stages and scope hardware fact collection ([#50](https://github.com/syllang/syl/pull/50))
- *(syl_elab+syl_sema)* restore partial TIR recovery tests and clear rustdoc warnings ([#20](https://github.com/syllang/syl/pull/20))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(syl_hir)* [**breaking**] encapsulate HirDesign fields behind getset accessors ([#16](https://github.com/syllang/syl/pull/16))
- *(frontend+backend+ide)* expand pipeline public type rustdoc
- *(syl_sema)* [**breaking**] drop empty SemanticCompiler entrypoint
- *(syl_elab)* split statement builtin lowering helpers
- *(syl_sema+syl_elab)* format stacked rebase follow-up
- *(syl_elab)* split next lowering helpers
- *(syl_elab)* drop unused numbering request shims
- *(syl_elab)* tighten numbering helper boundaries
- *(syl_elab)* format numbering rebase follow-up
- *(syl_elab)* split numbering request structs
- *(syl_sema+syl_elab)* split oversized body helpers
- *(syl_elab)* simplify local elaboration helpers
- *(syl_elab+syl_sema+syl_syntax)* apply rustfmt baseline fixes
- *(api+syl_elab+sylc)* align public api surface
- *(conformance+syl_elab+sylc)* align builtin fixture names
## `syl_sema` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_sema-v0.1.0) - 2026-12-30

### Added

- *(syl_sema)* allow explicit open outputs on placed cells ([#193](https://github.com/syllang/syl/pull/193))
- *(syl_session)* page signal choices and direct connections ([#188](https://github.com/syllang/syl/pull/188))
- *(syl_sema)* preserve signed and unsigned constant words past 64 bits ([#175](https://github.com/syllang/syl/pull/175))
- *(syl_sema)* check payload and valid alignment through a fixed pipeline ([#105](https://github.com/syllang/syl/pull/105))
- *(syl_sema)* check state transitions and expose FSM graphs ([#104](https://github.com/syllang/syl/pull/104))
- *(syl_sema)* select cell defaults before required domain arguments ([#95](https://github.com/syllang/syl/pull/95))
- *(syl_sema)* attach read-only observers to connected interface views ([#76](https://github.com/syllang/syl/pull/76))
- *(syl_elab)* format typed monitor payloads with their declared layout ([#75](https://github.com/syllang/syl/pull/75))
- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(syl_sema+ide+api)* add references, rename, workspace symbols, inlay hints, semantic tokens, and signature help ([#29](https://github.com/syllang/syl/pull/29))
- *(frontend+ide+toolchain)* complete fn/map type checks, cycle diagnostics, and duplicate module errors ([#25](https://github.com/syllang/syl/pull/25))
- *(syl_sema+syl_syntax+sylc)* lower runtime error stmt to sv error
- *(syl_sema)* tighten returned endpoint field access
- *(syl_elab+syl_sema)* close deterministic elaboration numbering
- *(syl_elab+syl_sema)* close mutable elaboration local loop
- *(frontend+backend+sylc)* lower clocked assert statements
- *(syl_elab+syl_sema+sylc)* lower runtime error statements to SystemVerilog $error
- *(syl_sema)* tighten returned endpoint field access
- *(frontend)* implement structured const software structs
- *(syl_sema+syl_syntax)* lowercase software builtin type names
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(syl_elab)* keep unresolved instance bounds visible before RTL emission ([#169](https://github.com/syllang/syl/pull/169))
- *(syl_sema)* diagnose overlapping unique guards at constant call arguments ([#166](https://github.com/syllang/syl/pull/166))
- *(syl_sema)* preserve signed and natural values through constant evaluation ([#165](https://github.com/syllang/syl/pull/165))
- *(syl_sema)* check nested constant field projections at the use site ([#160](https://github.com/syllang/syl/pull/160))
- *(syl_sema)* order constant dependencies and lower aliases iteratively ([#159](https://github.com/syllang/syl/pull/159))
- *(syl_sema)* bound missing field reports and reuse record lookups ([#157](https://github.com/syllang/syl/pull/157))
- *(syl_sema)* point return and branch diagnostics to the conflicting expression ([#156](https://github.com/syllang/syl/pull/156))
- *(syl_sema)* reject missing arguments without capturing caller signals ([#152](https://github.com/syllang/syl/pull/152))
- *(syl_sema)* validate constant calls and share argument ordering ([#151](https://github.com/syllang/syl/pull/151))
- *(syl_sema)* check view declarations and preserve partial interfaces ([#149](https://github.com/syllang/syl/pull/149))
- *(syl_sema)* check aggregate field sets and preserve their source ranges ([#148](https://github.com/syllang/syl/pull/148))
- *(syl_sema)* diagnose missing inputs before emitting a floating instance ([#147](https://github.com/syllang/syl/pull/147))
- *(syl_elab)* decode selected inout drives and preserve tri-state enables ([#133](https://github.com/syllang/syl/pull/133))
- *(syl_sema)* name projected storage in direct-drive diagnostics ([#131](https://github.com/syllang/syl/pull/131))
- *(syl_sema)* preserve array lengths at package and synthesis boundaries ([#127](https://github.com/syllang/syl/pull/127))
- *(syl_sema)* preserve natural parameter widths and bound static expansion ([#117](https://github.com/syllang/syl/pull/117))
- *(syl_query)* jump to type references and invalidate stale hardware views ([#109](https://github.com/syllang/syl/pull/109))
- *(syl_sema)* retain packed values and validate specialized dimensions ([#102](https://github.com/syllang/syl/pull/102))
- *(syl_sema)* check concrete loop guards and capture mutable arguments ([#101](https://github.com/syllang/syl/pull/101))
- *(syl_session)* check specialized hardware guards and track their dependencies ([#99](https://github.com/syllang/syl/pull/99))
- *(syl_sema)* retain caller-bound dimensions through packed layouts ([#98](https://github.com/syllang/syl/pull/98))
- *(syl_elab)* distinguish covered dynamic reads from raw memory handles ([#88](https://github.com/syllang/syl/pull/88))
- *(syl_elab)* preserve nested field offsets and reject nonexistent lanes ([#77](https://github.com/syllang/syl/pull/77))
- *(syl_sema)* validate generic defaults and preserve hardware widths ([#56](https://github.com/syllang/syl/pull/56))
- *(syl_sema)* preserve interface directions across arrays of endpoints ([#49](https://github.com/syllang/syl/pull/49))
- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))
- *(syl_sema)* coerce constant nats in hardware branches and map returns ([#27](https://github.com/syllang/syl/pull/27))
- *(frontend+sylc)* avoid capturing user-defined error calls
- *(syl_sema)* thread assert stmt context through control blocks
- *(syl_sema)* close struct const fn call path
- *(syl_sema)* rewrite fn struct field assignments
- *(syl_syntax+syl_sema+syl_elab)* close typed mutable struct locals and parser shadowing
- *(syl_elab+syl_sema)* close mutable local state propagation and field assign
- *(syl_syntax+syl_sema+syl_elab)* restore mutable local elaboration candidate
- *(syl_sema+sylc)* satisfy post-rebase review gates
- *(syl_sema)* gate test-only const evaluator helper
- *(syl_elab+syl_hir+syl_sema)* resolve struct const defs by visible owner
- *(syl_elab+syl_sema+examples)* complete lowercase builtin type migration

### Other

- *(syl_sema)* resolve local constant words on demand ([#182](https://github.com/syllang/syl/pull/182))
- *(syl_session)* reuse constant alias analysis and package names ([#164](https://github.com/syllang/syl/pull/164))
- *(syl_hw)* drop the unused strum runtime dependency ([#146](https://github.com/syllang/syl/pull/146))
- *(syl_elab+syl_sema)* restore partial TIR recovery tests and clear rustdoc warnings ([#20](https://github.com/syllang/syl/pull/20))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(syl_sema)* derive getset accessors for semantic fact aggregates ([#18](https://github.com/syllang/syl/pull/18))
- *(syl_sema)* encapsulate TirDesign behind getset and builder ([#17](https://github.com/syllang/syl/pull/17))
- *(syl_hir)* [**breaking**] encapsulate HirDesign fields behind getset accessors ([#16](https://github.com/syllang/syl/pull/16))
- *(syl_sema)* split HirResolver insert path into its own module ([#15](https://github.com/syllang/syl/pull/15))
- *(frontend+backend+ide)* expand pipeline public type rustdoc
- *(syl_sema)* [**breaking**] drop empty SemanticCompiler entrypoint
- *(syl_sema+syl_elab)* format stacked rebase follow-up
- *(syl_sema)* split semantic facts coverage
- *(syl_sema)* split const_mir lower tests
- *(syl_sema+syl_elab)* split oversized body helpers
- *(syl_sema)* apply rustfmt to elaboration body check
- *(syl_sema)* narrow elaboration check helper params
- *(syl_elab+syl_sema+syl_syntax)* apply rustfmt baseline fixes
- *(syl_sema)* trim capability checker line budget
- *(syl_sema)* split capability field schema helpers
- *(syl_sema)* apply rustfmt baseline fixes
- *(syl_sema)* split const mir and semantic facts
- *(syl_hir+syl_sema+syl_syntax)* apply rustfmt baseline fixes
- *(syl_sema)* apply rustfmt baseline fixes
## `syl_hir` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_hir-v0.1.0) - 2026-12-30

### Added

- *(syl_sema)* select cell defaults before required domain arguments ([#95](https://github.com/syllang/syl/pull/95))
- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(frontend)* implement structured const software structs
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(syl_sema)* check view declarations and preserve partial interfaces ([#149](https://github.com/syllang/syl/pull/149))
- *(syl_sema)* check aggregate field sets and preserve their source ranges ([#148](https://github.com/syllang/syl/pull/148))
- *(syl_sema)* retain caller-bound dimensions through packed layouts ([#98](https://github.com/syllang/syl/pull/98))
- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))
- *(syl_elab+syl_hir+syl_sema)* resolve struct const defs by visible owner

### Other

- *(syl_hw)* drop the unused strum runtime dependency ([#146](https://github.com/syllang/syl/pull/146))
- *(syl_hir)* [**breaking**] encapsulate HirDesign fields behind getset accessors ([#16](https://github.com/syllang/syl/pull/16))
- *(syl_hir+syl_sema+syl_syntax)* apply rustfmt baseline fixes
## `syl_syntax` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_syntax-v0.1.0) - 2026-12-30

### Added

- *(syl_sema)* check payload and valid alignment through a fixed pipeline ([#105](https://github.com/syllang/syl/pull/105))
- *(syl_sema)* check state transitions and expose FSM graphs ([#104](https://github.com/syllang/syl/pull/104))
- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(examples+syl_sim+syl_syntax)* [**breaking**] replace standard library 1.0 in-place with generic <T> streams, AsyncFifo, ByteMaskedRam, backpressured arbiters and buses ([#43](https://github.com/syllang/syl/pull/43))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(syl_sema+syl_syntax+sylc)* lower runtime error stmt to sv error
- *(frontend)* implement structured const software structs
- *(syl_sema+syl_syntax)* lowercase software builtin type names
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(syl_sema)* check view declarations and preserve partial interfaces ([#149](https://github.com/syllang/syl/pull/149))
- *(syl_syntax)* handle contextual package names and anonymous Verilator nodes ([#74](https://github.com/syllang/syl/pull/74))
- *(syl_syntax)* preserve hardware expressions and incomplete edits in the formatter ([#63](https://github.com/syllang/syl/pull/63))
- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))
- *(frontend+sylc)* avoid capturing user-defined error calls
- *(syl_syntax+syl_sema+syl_elab)* close typed mutable struct locals and parser shadowing
- *(syl_syntax+syl_sema+syl_elab)* restore mutable local elaboration candidate

### Other

- *(syl_hw)* drop the unused strum runtime dependency ([#146](https://github.com/syllang/syl/pull/146))
- *(syl_emit)* share SystemVerilog names and prevent generated collisions ([#59](https://github.com/syllang/syl/pull/59))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(syl_syntax)* split Parser methods by concern ([#14](https://github.com/syllang/syl/pull/14))
- *(syl_sema)* [**breaking**] drop empty SemanticCompiler entrypoint
- *(syl_elab+syl_sema+syl_syntax)* apply rustfmt baseline fixes
- *(syl_hir+syl_sema+syl_syntax)* apply rustfmt baseline fixes
## `syl_emit` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_emit-v0.1.0) - 2026-12-30

### Added

- *(syl_sema)* allow explicit open outputs on placed cells ([#193](https://github.com/syllang/syl/pull/193))
- *(sylc)* emit and synthesize a selected top with consistent interface widths ([#179](https://github.com/syllang/syl/pull/179))
- *(syl_sema)* select cell defaults before required domain arguments ([#95](https://github.com/syllang/syl/pull/95))
- *(sylc)* trace mismatches to Syl and generated RTL ([#71](https://github.com/syllang/syl/pull/71))
- *(syl_emit)* map generated RTL to stable source locations ([#58](https://github.com/syllang/syl/pull/58))
- *(syl_emit)* emit a selected top and its transitive implementation files ([#57](https://github.com/syllang/syl/pull/57))
- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(language+cli+toolchain)* add native 4-state simulator, VCD tracer, and sylc sim CLI ([#33](https://github.com/syllang/syl/pull/33))
- *(language+cli+toolchain)* add concrete word-level syl_sim IR and SCC scheduling ([#32](https://github.com/syllang/syl/pull/32))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(language+cli+toolchain)* disambiguate cross-module hardware names and emit multi-file SV ([#26](https://github.com/syllang/syl/pull/26))
- *(frontend+backend+sylc)* lower clocked assert statements
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(syl_elab)* decode selected inout drives and preserve tri-state enables ([#133](https://github.com/syllang/syl/pull/133))
- *(syl_sema)* preserve array lengths at package and synthesis boundaries ([#127](https://github.com/syllang/syl/pull/127))
- *(syl_sema)* preserve natural parameter widths and bound static expansion ([#117](https://github.com/syllang/syl/pull/117))
- *(syl_elab)* preserve nested field offsets and reject nonexistent lanes ([#77](https://github.com/syllang/syl/pull/77))
- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))
- *(syl_emit)* normalize bool param literals

### Other

- *(examples)* specify simulation limits, RTL and library contracts ([#145](https://github.com/syllang/syl/pull/145))
- *(syl_emit)* share SystemVerilog names and prevent generated collisions ([#59](https://github.com/syllang/syl/pull/59))
- *(examples+syl_emit+sylc)* add 4-shape synthesizable simulation benchmark workloads ([#34](https://github.com/syllang/syl/pull/34))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(frontend+backend+ide)* expand pipeline public type rustdoc
## `syl_sv_names` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_sv_names-v0.1.0) - 2026-12-30

### Other

- *(syl_emit)* share SystemVerilog names and prevent generated collisions ([#59](https://github.com/syllang/syl/pull/59))
## `syl_hw` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_hw-v0.1.0) - 2026-12-30

### Added

- *(syl_sema)* allow explicit open outputs on placed cells ([#193](https://github.com/syllang/syl/pull/193))
- *(syl_session)* bind verified firmware images to project instances ([#183](https://github.com/syllang/syl/pull/183))
- *(sylc)* emit and synthesize a selected top with consistent interface widths ([#179](https://github.com/syllang/syl/pull/179))
- *(syl_session)* export and verify portable hardware instances ([#177](https://github.com/syllang/syl/pull/177))
- *(syl_hw)* build checked RTL bundles and compare synthesis reports ([#61](https://github.com/syllang/syl/pull/61))
- *(syl_emit)* emit a selected top and its transitive implementation files ([#57](https://github.com/syllang/syl/pull/57))
- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(language+cli+toolchain)* add concrete word-level syl_sim IR and SCC scheduling ([#32](https://github.com/syllang/syl/pull/32))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(language+cli+toolchain)* disambiguate cross-module hardware names and emit multi-file SV ([#26](https://github.com/syllang/syl/pull/26))
- *(frontend+backend+sylc)* lower clocked assert statements
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(syl_hw)* protect firmware images and report failed output writes ([#53](https://github.com/syllang/syl/pull/53))

### Other

- *(syl_hw)* drop the unused strum runtime dependency ([#146](https://github.com/syllang/syl/pull/146))
- *(syl_elab)* share instance selection and identify replay sources ([#89](https://github.com/syllang/syl/pull/89))
- *(frontend+backend+ide)* expand pipeline public type rustdoc
## `syl_span` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_span-v0.1.0) - 2026-12-30

### Added

- *(syl_emit)* map generated RTL to stable source locations ([#58](https://github.com/syllang/syl/pull/58))
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Other

- *(syl_span)* bound UTF-16 lookups on long generated lines ([#158](https://github.com/syllang/syl/pull/158))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))

See the [upgrade guide](docs/upgrade.md) for migration steps and example checks.

## `sylc` - [0.1.0](https://github.com/syllang/syl/releases/tag/sylc-v0.1.0) - 2026-12-27

### Added

- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(examples+syl_sim+syl_syntax)* [**breaking**] replace standard library 1.0 in-place with generic <T> streams, AsyncFifo, ByteMaskedRam, backpressured arbiters and buses ([#43](https://github.com/syllang/syl/pull/43))
- *(syl_sim+sylc+toolchain)* add Cranelift JIT and single-trace cost routing ([#40](https://github.com/syllang/syl/pull/40))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(syl_sim+sylc+toolchain)* productionize unified simulation backends, cost-model auto-router, CUDA cache, and VCD fault replay ([#37](https://github.com/syllang/syl/pull/37))
- *(language+sylc+toolchain)* add zero-alloc SoA CPU SIMD simulator and 2D Verilator benchmark ([#36](https://github.com/syllang/syl/pull/36))
- *(language+cli+toolchain)* add native 4-state simulator, VCD tracer, and sylc sim CLI ([#33](https://github.com/syllang/syl/pull/33))
- *(language+cli+toolchain)* add concrete word-level syl_sim IR and SCC scheduling ([#32](https://github.com/syllang/syl/pull/32))
- *(examples+tests+scripts)* add std CDC, RAM, and FIFO components with Verilator simulation ([#31](https://github.com/syllang/syl/pull/31))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(language+cli+toolchain)* disambiguate cross-module hardware names and emit multi-file SV ([#26](https://github.com/syllang/syl/pull/26))
- *(examples+scripts+sylc)* add std pulse/skid/arbiter components and Verilator sim harness ([#24](https://github.com/syllang/syl/pull/24))
- *(cli+ide+toolchain)* add syl.toml manifest, opaque summary loading, and sylc CLI upgrade ([#22](https://github.com/syllang/syl/pull/22))
- *(conformance+project+sylc)* expand conformance suite, README, and Verilator simulation ([#21](https://github.com/syllang/syl/pull/21))
- *(syl_elab+sylc)* lower clocked assert statements
- *(syl_sema+syl_syntax+sylc)* lower runtime error stmt to sv error
- *(frontend+backend+sylc)* lower clocked assert statements
- *(syl_elab+syl_sema+sylc)* lower runtime error statements to SystemVerilog $error
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))
- *(frontend+sylc)* avoid capturing user-defined error calls
- *(syl_elab+sylc)* lower symbolic const fn conditions
- *(syl_sema+sylc)* satisfy post-rebase review gates

### Other

- *(examples+syl_emit+sylc)* add 4-shape synthesizable simulation benchmark workloads ([#34](https://github.com/syllang/syl/pull/34))
- *(docs+syl_session+sylc)* share parsed snapshots and measure workspace scaling ([#23](https://github.com/syllang/syl/pull/23))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(syl_sema)* derive getset accessors for semantic fact aggregates ([#18](https://github.com/syllang/syl/pull/18))
- *(syl_sema)* [**breaking**] drop empty SemanticCompiler entrypoint
- *(sylc)* split regression capability cases
- *(sylc)* align builtin fixture names
- *(sylc)* sync lowercase builtin regression fixtures
- *(sylc)* sync lowercase builtin regression fixtures
- *(sylc)* cover struct const aggregate field elaboration
- *(api+syl_elab+sylc)* align public api surface
- *(conformance+syl_elab+sylc)* align builtin fixture names

## `syl_lsp` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_lsp-v0.1.0) - 2026-12-27

### Added

- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(syl_sema+ide+api)* add references, rename, workspace symbols, inlay hints, semantic tokens, and signature help ([#29](https://github.com/syllang/syl/pull/29))
- *(ide+toolchain)* add LSP manifest reload, incremental sync, and background DRC ([#28](https://github.com/syllang/syl/pull/28))
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Other

- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))

## `syl` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl-v0.1.0) - 2026-12-27

### Added

- *(language+cli+toolchain)* disambiguate cross-module hardware names and emit multi-file SV ([#26](https://github.com/syllang/syl/pull/26))
- *(cli+ide+toolchain)* add syl.toml manifest, opaque summary loading, and sylc CLI upgrade ([#22](https://github.com/syllang/syl/pull/22))
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

## `syl_query` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_query-v0.1.0) - 2026-12-27

### Added

- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(syl_sema+ide+api)* add references, rename, workspace symbols, inlay hints, semantic tokens, and signature help ([#29](https://github.com/syllang/syl/pull/29))
- *(ide+toolchain)* add LSP manifest reload, incremental sync, and background DRC ([#28](https://github.com/syllang/syl/pull/28))
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Other

- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(syl_syntax)* split Parser methods by concern ([#14](https://github.com/syllang/syl/pull/14))
- *(frontend+backend+ide)* expand pipeline public type rustdoc

## `syl_session` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_session-v0.1.0) - 2026-12-27

### Added

- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(ide+toolchain)* add LSP manifest reload, incremental sync, and background DRC ([#28](https://github.com/syllang/syl/pull/28))
- *(language+cli+toolchain)* disambiguate cross-module hardware names and emit multi-file SV ([#26](https://github.com/syllang/syl/pull/26))
- *(frontend+ide+toolchain)* complete fn/map type checks, cycle diagnostics, and duplicate module errors ([#25](https://github.com/syllang/syl/pull/25))
- *(cli+ide+toolchain)* add syl.toml manifest, opaque summary loading, and sylc CLI upgrade ([#22](https://github.com/syllang/syl/pull/22))
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))

### Other

- *(docs+syl_session+sylc)* share parsed snapshots and measure workspace scaling ([#23](https://github.com/syllang/syl/pull/23))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(frontend+backend+ide)* expand pipeline public type rustdoc
- *(syl_sema)* [**breaking**] drop empty SemanticCompiler entrypoint

## `syl_elab` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_elab-v0.1.0) - 2026-12-27

### Added

- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(language+cli+toolchain)* add native 4-state simulator, VCD tracer, and sylc sim CLI ([#33](https://github.com/syllang/syl/pull/33))
- *(language+cli+toolchain)* add concrete word-level syl_sim IR and SCC scheduling ([#32](https://github.com/syllang/syl/pull/32))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(language+cli+toolchain)* disambiguate cross-module hardware names and emit multi-file SV ([#26](https://github.com/syllang/syl/pull/26))
- *(frontend+ide+toolchain)* complete fn/map type checks, cycle diagnostics, and duplicate module errors ([#25](https://github.com/syllang/syl/pull/25))
- *(syl_elab+sylc)* lower clocked assert statements
- *(syl_elab+syl_sema)* close deterministic elaboration numbering
- *(syl_elab+syl_sema)* close mutable elaboration local loop
- *(frontend+backend+sylc)* lower clocked assert statements
- *(syl_elab+syl_sema+sylc)* lower runtime error statements to SystemVerilog $error
- *(frontend)* implement structured const software structs
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))
- *(syl_elab)* drop stale assertion helper imports
- *(syl_elab)* drop stale TirType import after replay
- *(syl_elab)* finalize rfc-007 rebase repair
- *(syl_elab)* unblock rfc-007 clippy rebase
- *(frontend+sylc)* avoid capturing user-defined error calls
- *(syl_elab)* restrict numbering summary concretization
- *(syl_elab+sylc)* lower symbolic const fn conditions
- *(syl_elab)* preserve symbolic software struct merges
- *(syl_elab)* materialize struct locals for const eval
- *(syl_syntax+syl_sema+syl_elab)* close typed mutable struct locals and parser shadowing
- *(syl_elab)* preserve mutable local value semantics through control flow
- *(syl_elab+syl_sema)* close mutable local state propagation and field assign
- *(syl_syntax+syl_sema+syl_elab)* restore mutable local elaboration candidate
- *(syl_elab)* split statement assert helpers
- *(syl_elab+syl_hir+syl_sema)* resolve struct const defs by visible owner
- *(syl_elab+syl_sema+examples)* complete lowercase builtin type migration

### Other

- *(syl_elab+syl_sema)* restore partial TIR recovery tests and clear rustdoc warnings ([#20](https://github.com/syllang/syl/pull/20))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(syl_hir)* [**breaking**] encapsulate HirDesign fields behind getset accessors ([#16](https://github.com/syllang/syl/pull/16))
- *(frontend+backend+ide)* expand pipeline public type rustdoc
- *(syl_sema)* [**breaking**] drop empty SemanticCompiler entrypoint
- *(syl_elab)* split statement builtin lowering helpers
- *(syl_sema+syl_elab)* format stacked rebase follow-up
- *(syl_elab)* split next lowering helpers
- *(syl_elab)* drop unused numbering request shims
- *(syl_elab)* tighten numbering helper boundaries
- *(syl_elab)* format numbering rebase follow-up
- *(syl_elab)* split numbering request structs
- *(syl_sema+syl_elab)* split oversized body helpers
- *(syl_elab)* simplify local elaboration helpers
- *(syl_elab+syl_sema+syl_syntax)* apply rustfmt baseline fixes
- *(api+syl_elab+sylc)* align public api surface
- *(conformance+syl_elab+sylc)* align builtin fixture names

## `syl_sema` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_sema-v0.1.0) - 2026-12-27

### Added

- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(syl_sema+ide+api)* add references, rename, workspace symbols, inlay hints, semantic tokens, and signature help ([#29](https://github.com/syllang/syl/pull/29))
- *(frontend+ide+toolchain)* complete fn/map type checks, cycle diagnostics, and duplicate module errors ([#25](https://github.com/syllang/syl/pull/25))
- *(syl_sema+syl_syntax+sylc)* lower runtime error stmt to sv error
- *(syl_sema)* tighten returned endpoint field access
- *(syl_elab+syl_sema)* close deterministic elaboration numbering
- *(syl_elab+syl_sema)* close mutable elaboration local loop
- *(frontend+backend+sylc)* lower clocked assert statements
- *(syl_elab+syl_sema+sylc)* lower runtime error statements to SystemVerilog $error
- *(syl_sema)* tighten returned endpoint field access
- *(frontend)* implement structured const software structs
- *(syl_sema+syl_syntax)* lowercase software builtin type names
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))
- *(syl_sema)* coerce constant nats in hardware branches and map returns ([#27](https://github.com/syllang/syl/pull/27))
- *(frontend+sylc)* avoid capturing user-defined error calls
- *(syl_sema)* thread assert stmt context through control blocks
- *(syl_sema)* close struct const fn call path
- *(syl_sema)* rewrite fn struct field assignments
- *(syl_syntax+syl_sema+syl_elab)* close typed mutable struct locals and parser shadowing
- *(syl_elab+syl_sema)* close mutable local state propagation and field assign
- *(syl_syntax+syl_sema+syl_elab)* restore mutable local elaboration candidate
- *(syl_sema+sylc)* satisfy post-rebase review gates
- *(syl_sema)* gate test-only const evaluator helper
- *(syl_elab+syl_hir+syl_sema)* resolve struct const defs by visible owner
- *(syl_elab+syl_sema+examples)* complete lowercase builtin type migration

### Other

- *(syl_elab+syl_sema)* restore partial TIR recovery tests and clear rustdoc warnings ([#20](https://github.com/syllang/syl/pull/20))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(syl_sema)* derive getset accessors for semantic fact aggregates ([#18](https://github.com/syllang/syl/pull/18))
- *(syl_sema)* encapsulate TirDesign behind getset and builder ([#17](https://github.com/syllang/syl/pull/17))
- *(syl_hir)* [**breaking**] encapsulate HirDesign fields behind getset accessors ([#16](https://github.com/syllang/syl/pull/16))
- *(syl_sema)* split HirResolver insert path into its own module ([#15](https://github.com/syllang/syl/pull/15))
- *(frontend+backend+ide)* expand pipeline public type rustdoc
- *(syl_sema)* [**breaking**] drop empty SemanticCompiler entrypoint
- *(syl_sema+syl_elab)* format stacked rebase follow-up
- *(syl_sema)* split semantic facts coverage
- *(syl_sema)* split const_mir lower tests
- *(syl_sema+syl_elab)* split oversized body helpers
- *(syl_sema)* apply rustfmt to elaboration body check
- *(syl_sema)* narrow elaboration check helper params
- *(syl_elab+syl_sema+syl_syntax)* apply rustfmt baseline fixes
- *(syl_sema)* trim capability checker line budget
- *(syl_sema)* split capability field schema helpers
- *(syl_sema)* apply rustfmt baseline fixes
- *(syl_sema)* split const mir and semantic facts
- *(syl_hir+syl_sema+syl_syntax)* apply rustfmt baseline fixes
- *(syl_sema)* apply rustfmt baseline fixes

## `syl_hir` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_hir-v0.1.0) - 2026-12-27

### Added

- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(frontend)* implement structured const software structs
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))
- *(syl_elab+syl_hir+syl_sema)* resolve struct const defs by visible owner

### Other

- *(syl_hir)* [**breaking**] encapsulate HirDesign fields behind getset accessors ([#16](https://github.com/syllang/syl/pull/16))
- *(syl_hir+syl_sema+syl_syntax)* apply rustfmt baseline fixes

## `syl_syntax` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_syntax-v0.1.0) - 2026-12-27

### Added

- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+toolchain)* [**breaking**] add zero-config std, sylc init/fmt/test, LSP member completion/rename, VS Code client and Salsa scaling ([#46](https://github.com/syllang/syl/pull/46))
- *(examples+syl_sim+syl_syntax)* [**breaking**] replace standard library 1.0 in-place with generic <T> streams, AsyncFifo, ByteMaskedRam, backpressured arbiters and buses ([#43](https://github.com/syllang/syl/pull/43))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(syl_sema+syl_syntax+sylc)* lower runtime error stmt to sv error
- *(frontend)* implement structured const software structs
- *(syl_sema+syl_syntax)* lowercase software builtin type names
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))
- *(frontend+sylc)* avoid capturing user-defined error calls
- *(syl_syntax+syl_sema+syl_elab)* close typed mutable struct locals and parser shadowing
- *(syl_syntax+syl_sema+syl_elab)* restore mutable local elaboration candidate

### Other

- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(syl_syntax)* split Parser methods by concern ([#14](https://github.com/syllang/syl/pull/14))
- *(syl_sema)* [**breaking**] drop empty SemanticCompiler entrypoint
- *(syl_elab+syl_sema+syl_syntax)* apply rustfmt baseline fixes
- *(syl_hir+syl_sema+syl_syntax)* apply rustfmt baseline fixes

## `syl_emit` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_emit-v0.1.0) - 2026-12-27

### Added

- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(language+cli+toolchain)* add native 4-state simulator, VCD tracer, and sylc sim CLI ([#33](https://github.com/syllang/syl/pull/33))
- *(language+cli+toolchain)* add concrete word-level syl_sim IR and SCC scheduling ([#32](https://github.com/syllang/syl/pull/32))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(language+cli+toolchain)* disambiguate cross-module hardware names and emit multi-file SV ([#26](https://github.com/syllang/syl/pull/26))
- *(frontend+backend+sylc)* lower clocked assert statements
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Fixed

- *(language+sylc+toolchain)* [**breaking**] enforce strict hardware type/match soundness, combinational loop DRC, CDC/reset invariants and formal SV emission ([#44](https://github.com/syllang/syl/pull/44))
- *(syl_emit)* normalize bool param literals

### Other

- *(examples+syl_emit+sylc)* add 4-shape synthesizable simulation benchmark workloads ([#34](https://github.com/syllang/syl/pull/34))
- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
- *(frontend+backend+ide)* expand pipeline public type rustdoc

## `syl_hw` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_hw-v0.1.0) - 2026-12-27

### Added

- *(language+sylc+api)* [**breaking**] add full signed hardware operators, multi-radix literals, bit conversions, clog2 and initialized masked memories ([#45](https://github.com/syllang/syl/pull/45))
- *(language+sylc+api)* add clocked log statements and formatted assertion replay ([#38](https://github.com/syllang/syl/pull/38))
- *(language+cli+toolchain)* add concrete word-level syl_sim IR and SCC scheduling ([#32](https://github.com/syllang/syl/pull/32))
- *(language+sylc+api)* add CDC static checks, reset polarity qualifiers, and RAM primitives ([#30](https://github.com/syllang/syl/pull/30))
- *(language+cli+toolchain)* disambiguate cross-module hardware names and emit multi-file SV ([#26](https://github.com/syllang/syl/pull/26))
- *(frontend+backend+sylc)* lower clocked assert statements
- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Other

- *(frontend+backend+ide)* expand pipeline public type rustdoc

## `syl_span` - [0.1.0](https://github.com/syllang/syl/releases/tag/syl_span-v0.1.0) - 2026-12-27

### Added

- *(.)* add initial Syl compiler baseline ([#1](https://github.com/syllang/syl/pull/1))

### Other

- *(language+sylc+toolchain)* move analysis ownership to Salsa queries ([#19](https://github.com/syllang/syl/pull/19))
