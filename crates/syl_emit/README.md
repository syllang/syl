# syl_emit

## Responsibilities

`syl_emit` owns backend emission from normalized and validated HWIR to SystemVerilog text,
along with the backend-local SV AST used for emission and debug dumps. This private tree is
the SystemVerilog intermediate representation (SV IR).

The public backend entry point is `SystemVerilogBackend` (`new` and `Default`). Single-string
emission runs through `emit`, `emit_with_options`, `emit_top_with_options`, and
`emit_mapped_with_options`. Multi-file bundle emission runs through `emit_files`,
`emit_files_with_options`, and `emit_top_files_with_options`. Structural inspection runs
through `debug_dump`.

Reachable-top emission (`emit_top_with_options`, `emit_top_files_with_options`, and
`emit_mapped_with_options` with `Some(top)`) selects one defined top module and its transitive
dependencies in dependency order. External cells are excluded from emitted RTL and bundle
filelists and require separately linked implementations.

For dynamic bit selections and indexed part-selects on an `inout` port, the emitter generates
static lane drivers. A lane drives high impedance when it is unselected or its tri-state
enable is low. For a child output connected to dynamically selected pins, a temporary wire
carries the output of a single child instance to the decoder. This transformation applies to
continuous assignments and output connections.

Each emission entry point normalizes and validates the complete HWIR with
`syl_hw::HwNormalizer::normalize` before applying an optional `select_top`. A bad module
elsewhere in the input can therefore fail a selected-top request. Emission checks the
structure of the lowered SV IR and the block and delimiter balance of each printed source.
Single-string emission prints before both checks, while bundle emission checks the SV IR
before printing individual files. `debug_dump` stops after normalization and lowering. Use a
SystemVerilog tool for full language and synthesis checks.

## Inputs

- `syl_hw::ParametricHwDesign` produced by `syl_elab`
- `syl_hw` normalization and validation entry points (`syl_hw::HwNormalizer`) for
  backend-independent HW checks
- `EmitOptions` (`source_comments`, `header_comment`) and an optional `SourceLocationLookup`
  returning `SourceLocation` for emitted source comments
- optional top module name for reachable-top emission

`EmitOptions::default()` includes the generated header and leaves source comments off. Enable
them with `with_source_comments(true)`. The lookup receives the source index and start byte
offset. When no location is available, the comment uses the source index and byte span.

## Outputs

- emitted SystemVerilog source text (`String`)
- source-mapped single-string output (`EmittedSvSource`) pairing emitted text with per-module
  `SvModuleMap` and `SvSymbol` records using UTF-8 half-open byte offsets (`start_byte`,
  `end_byte`), `syl_hw::HwOrigin` provenance, generate scopes (including
  `generate_else_label`), symbolic widths and depths, port directions, and instance target
  metadata
- multi-file bundle output (`EmittedSvBundle`) with dependency-ordered `EmittedSvFile` entries
  (one `.sv` file per emitted module), file-relative `SvModuleMap` and `SvSymbol` records, and
  a newline-delimited `filelist` (`filelist`, `filelist_lines`)
- backend-local SV IR debug dump text from `debug_dump`
- structured errors via `CompileError` and `VerilogError` (`CompileError::InvalidHwir` on
  normalization failure, `CompileError::Top` wrapping `syl_hw::HwSelectionError` on
  top-selection failure, `CompileError::UnsupportedHwir` on unsupported constructs, and
  `CompileError::Verilog` for structural or emitted syntax errors including
  `VerilogError::UnsupportedFunctionCall`)

Use `EmittedSvSource::content()` with `modules()` for a single string. In a bundle, pair each
file's `content()` with its own `module_map()`. The offsets identify declaration names within
that exact text. Re-emitting with different comment options can move the offsets. The backend
returns these values in memory. Callers choose where to write them.

## Allowed Dependencies

Normal workspace dependencies are `syl_hw` and `syl_sv_names`. The normal external dependency
is `thiserror`. This crate declares no dev dependencies.

- `syl_hw`
- `syl_sv_names`
- `thiserror`

## Forbidden Dependencies

- `syl_syntax`
- `syl_hir`
- `syl_sema`
- `syl_elab`
- `syl_session`
- `syl_query`
- `syl_lsp`
- `tokio`
- `tower-lsp`

## Allowed Responsibilities

- lower HWIR into backend-specific SV IR, including dynamic `inout` pin decoders
- invoke HWIR normalization before backend lowering
- validate backend-local SV IR structure and emitted SystemVerilog text
- print SystemVerilog text, multi-file bundles, and declaration symbol maps

## Forbidden Responsibilities

- repair frontend semantic errors
- own backend-independent HW validation rules
- perform name resolution, type checking, or elaboration
- own workspace loading, editor queries, or LSP transport

## Public Surface Policy

Public items exist because CLI, facade, and integration tests need a stable backend entry
point (`SystemVerilogBackend`), emission options and source lookup types (`EmitOptions`,
`SourceLocation`, `SourceLocationLookup`), source-map and bundle outputs (`EmittedSvSource`,
`EmittedSvBundle`, `EmittedSvFile`, `SvModuleMap`, `SvSymbol`, `generate_else_label`), and
structured backend errors (`CompileError`, `VerilogError`). Internal SV IR nodes, validators,
pin decoders, and lowering helpers stay private so the public surface remains tied to HWIR
input, backend entry points, and emitted SystemVerilog output.
