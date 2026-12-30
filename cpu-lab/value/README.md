# Whole-value bundle updates

`update(row, done: 1, status.fault: fault)` constructs a packed bundle in a
cell or map. It follows Syl's existing named argument syntax. The first
argument is a readable bundle expression. All replacements read the same
input environment, so `update(r, a: r.b, b: r.a)` swaps the two fields.
An ordinary user map named `update` still resolves before the intrinsic.

Specify one or more disjoint static field paths. Updating both `status`
and `status.fault` is ambiguous in either order. Array indices are not
field labels. To update indexed rows, select a whole next value per row
and choose a conflict policy at the request interface. Only a whole
register can appear to the left of `next`.

The compiler lowers updates to packed projections and concatenations in
declaration order. Computed bases use a local combinational wire. The same
logic handles map and cell expressions. No simulator or RTL operator is
needed. Slices preserve X and Z on fields that were not changed.

## Reproduce from the repository root

Use Python 3, Icarus Verilog with SystemVerilog support, and a baseline
`sylc` from 0296e999 for the first comparison. Set `BASELINE` to its path.

```sh
cargo build --locked -p sylc
candidate="${CARGO_TARGET_DIR:-target}/debug/sylc"
python3 -IB cpu-lab/value/tests/test_next.py "$BASELINE" "$candidate"
python3 -IB cpu-lab/value/tests/test_update.py "$candidate"
cargo test --locked -p syl_syntax -p syl_hir -p syl_query -p syl_sema -p syl_elab
```

The two scripts compare baseline diagnostics, source maps and emitted RTL,
then exercise 256 deterministic writeback and DMA acknowledgment steps on
both native simulation and Icarus. Each step checks manual aggregates,
map and cell updates, two registered results, a swap and a chained update
against the Python packed-bit model. The DMA descriptor represents an
active channel receiving one successful four-byte write acknowledgment.
