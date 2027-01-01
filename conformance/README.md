# Syl Conformance Suite

The Syl conformance suite locks down language parsing, static semantics, hardware elaboration, and SystemVerilog emission through standalone file fixtures. Because [`conformance_test.rs`](../crates/sylc/tests/conformance_test.rs) discovers fixtures automatically from the directory tree, contributors can add positive and negative compiler regression cases without modifying Rust test harness code.

Run the entire conformance matrix from the repository root:

```sh
cargo test -p sylc --test conformance_test
```

## Stage partitions & isolation rules

Every `.syl` fixture is compiled as an isolated unit—adjacent files in the same directory never share scope or implicit imports. Fixtures are partitioned by compiler pipeline stage and expected outcome (`positive` vs. `negative`):

- **Positive cases** must complete their target stage cleanly with zero diagnostics.
- **Negative cases** must pass every *earlier* stage cleanly and fail specifically inside the named stage. A syntax or type error never accidentally satisfies an `elab` test.

| Partition | Positive coverage | Negative coverage |
| --- | --- | --- |
| `parse` | Constants and `map` functions, packed bundles, directional interface views, enum `match` arms, generics, `place`/`inplace`, clocked registers, and `select` | Missing expressions, malformed generic kinds, missing match arrows or view fields, and unclosed declarations |
| `sema` | Pure bundle maps, directional view permissions, enum discriminants, generic defaults, and compile-time `const` width calculations | Unknown types or arguments, duplicate discriminants, missing aggregate fields, writes to `in` ports, impure maps, and runtime hardware signals inside static `if` |
| `elab` | Disjoint bit and array-element drivers, guarded drivers, `const` evaluation and replication, `place`/`inplace` expansion, and clocked register updates | Duplicate hardware drivers, whole/slice and array/bit driver overlaps, partially driven outputs, undriven reads, conflicting cell instances, and duplicate `next` drivers |
| `backend` | Byte-exact SystemVerilog snapshots for module hierarchy, generic specialization/inlining, enum maps, packed bundle layout, views, registers, and replication | Malformed HWIR module/binding/reference/instance identifiers, multi-error aggregation, and unsupported SystemVerilog function calls |

Alongside the four stage partitions, `conformance_test` verifies compatibility across `examples/std` and `examples/std_user`, and runs differential lossless CST round-trip checks across parser fixtures.

End-to-end functional equivalence of emitted SystemVerilog runs as a companion integration test:

```sh
cargo test -p sylc --test verilator_sim_test -- --nocapture
```

`verilator_sim_test` invokes the compiled `sylc` binary on the MVP ALU and counter designs (including a 4-bit parameter override exercising counter wraparound), compiles C++ testbenches via `verilator --cc --exe --build`, and executes them. Hosts without Verilator or a C++ compiler emit an explicit `SKIP` notice, while any RTL compilation or simulation mismatch fails the suite. Both `conformance_test` and `verilator_sim_test` run automatically inside `scripts/quality_gate.sh`.

## Adding new conformance fixtures

Choose a descriptive snake_case filename `name.syl` inside `conformance/<stage>/<positive|negative>/` using the smallest self-contained program that exercises the target rule. When testing boundary conditions—such as adjacent disjoint bit slices versus overlapping slices—add paired positive and negative fixtures together.

### Negative diagnostic expectations (`.codes`)

Every negative fixture requires a sibling `name.codes` file listing the expected diagnostic codes, one per line, in exact reporting order:

- The harness compares the complete diagnostic code sequence, including repeated codes, and rejects empty `.codes` files.
- Matching against stable diagnostic codes rather than prose messages allows error wording and hints to improve without breaking conformance tests.

### Positive backend snapshots (`.sv`)

Every positive fixture under `conformance/backend/positive/` requires a sibling `name.sv` golden snapshot. Generate the initial SystemVerilog output with `sylc`, then review its module ports, packed widths, continuous assignments, and `always_ff` blocks carefully before committing:

```sh
cargo run -p sylc -- --out conformance/backend/positive/name.sv conformance/backend/positive/name.syl
```

The conformance runner compares `name.sv` byte-for-byte against fresh `sylc` output and never overwrites golden files automatically.

## Negative backend HWIR fixtures (`.hwir`)

Because `syl_sema` and `syl_elab` reject malformed hardware designs before code generation, negative backend tests cannot be expressed in valid Syl source. Instead, `conformance/backend/negative/` uses a compact `.hwir` line-oriented DSL that builds `ParametricHwDesign` nodes directly and feeds them straight to `SystemVerilogBackend::emit` to test `syl_hw` and `syl_emit` validation boundaries.

Each `.hwir` file pairs with a sibling `.codes` file and uses one whitespace-separated directive per line:

| Directive | Action |
| --- | --- |
| `module NAME` / `end` | Open and close a hardware module definition (empty modules are permitted) |
| `input WIDTH NAME` / `output WIDTH NAME` | Declare an input or output port with a single-token width |
| `drive LHS RHS` | Emit a continuous assignment between two signal identifiers |
| `call LHS FUNCTION` | Drive `LHS` from a zero-argument HWIR function call `FUNCTION()` |
| `instance TARGET NAME` | Instantiate module `TARGET` as `NAME` with no port bindings |

Blank lines and comment lines beginning with `#` are ignored; unknown directives, unclosed modules, items outside a `module ... end` block, or empty files fail the harness immediately.

For example, driving an output from an undeclared identifier:

```text
module Top
output 8 y
drive y missing
end
```

produces the `.codes` expectation `E_HW_UNKNOWN_REFERENCE`. The fixture adapter in [`conformance_backend_test.rs`](../crates/sylc/tests/support/conformance_backend_test.rs) maps `HwValidationDiagnostic` and `VerilogError` enum variants deterministically onto `E_HW_*` and `E_SV_*` suite codes (failing if any variant is unmapped), so adding new `.hwir` cases with existing directives and error variants requires zero Rust changes.
