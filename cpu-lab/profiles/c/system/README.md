# P with a downstream two-source operation

Use a native compiler that supports the four-argument `@partition` across
imported selectors. From the repository root, set `SYLC` to the absolute
path of this compiler and put Icarus and vvp on PATH. Each test creates a
new directory and uses the installed execution and memory ports.

```sh
work=$(mktemp -d)
python3 -IB cpu-lab/tests/native/system_test.py --out "$work/classify"
python3 -IB cpu-lab/tests/native/system_test.py --out "$work/recovery" --recovery
python3 -IB cpu-lab/tests/ooo/extension_test.py --root cpu-lab/profiles/c --out "$work/extension"
```

The additional operation in `../bindings/extra.syl` consumes two registers
and uses the ALU writeback slot. Its predicate also enters the partition
checked against the actual P0 selector and the LA32R base reservation.
Both the bare P project and the `PInstalled` root import this module.

`PInstalled` forwards the P interface and adds two three-bit operation
outputs. Sample `operation0` or `operation1` only when the corresponding
commit is valid. Codes 0 to 5 have the existing `p_extension` meaning and
6 is the downstream XOR. The probe classifies the retired word and never
feeds issue or wakeup. Its extra hardware should be counted separately
when comparing area with a bare P core.

The first test rejects collisions with ADD4 and the base integer map,
checks retirement identity and destination values against the LA32R model,
and compares pre- and post-edge samples with the emitted RTL. The second
test uses a tiny generation field, delayed responses, killed reads, MMIO
and a stalled command during local reset. The third runs the shared P
extension workload directly against the underlying CPU.
