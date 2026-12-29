# syl_csr

## Responsibilities

Validate a versioned register map and generate matching hardware, software
constants and a human-readable register reference from one checked layout.

## Inputs

One TOML document with `schema_version = 1`, a cell name, address and data
widths, and registers containing byte offsets and bit fields. Each field has
a name, least significant bit, width and access kind. Stored fields require
a reset value. Maps, registers and fields can carry plain-text descriptions.

## Outputs

- Source-located diagnostics from `syl_span`
- A synthesizable Syl cell implementing the standard SimpleBus slave interface
- C and Rust constants and a Markdown register reference

## Allowed Dependencies

`syl_span` for diagnostics, `syl_syntax` for identifier checks, `serde` and
`toml` for the input schema.

## Forbidden Dependencies

Compiler internals, `syl_session`, `syl_emit`, the CLI and editor crates.

## Allowed Responsibilities

Check the schema, compute field layouts, enforce access and bus semantics,
and render deterministic text in memory.

## Forbidden Responsibilities

File I/O, project resolution, Syl type checking, elaboration and RTL lowering.

## Public Surface Policy

Only the validated register map, its parser and rendering entry points are
public. Input records and partially checked layouts remain private.
