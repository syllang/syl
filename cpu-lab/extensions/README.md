# FX execution units

Build from `cpu-lab` with `--package-root .`. Import individual symbols from
`extensions.fx`. All arithmetic is unsigned, registers use a rising edge and
a synchronous active-high system reset. The host owns register reads, writeback,
permission, architectural retirement and the decision to enable an instruction.

## Decode and placement

The RV32 custom-0 maps in [fx.syl](fx.syl) match funct7, funct3 and opcode.
All four instructions read rs1 and rs2 and produce one rd value.

| Decode map | Execution | Result |
| --- | --- | --- |
| `is_add4` | `add4(lhs, rhs)` | Four independent byte sums modulo 256, combinational |
| `is_freeze` | `FreezeDiv<T>` | Unsigned quotient after 32 enabled iterations, all ones for divisor zero |
| `is_cfu` | First `CountCfu<T>` | Low 32 bits of rs1 + rs2 + incremented private count |
| `is_cfu1` | Second `CountCfu<T>` | Same operation with separate state |

[Add4Pair](add4_pair.syl) illustrates a single decode and two candidate
execution lanes for one instruction. The host selects one matching lane and
supplies its operands. Only matched results are meaningful. A disabled lane
ties its outputs low. With both disabled and `REQUIRED=false`, every instruction
is unrecognized by this extension. The host can continue normal decode and trap
if no unit matches. Removing the last required placement or enabling ADD4 with
XLEN other than 32 triggers `compile_error`. On Syl 0296e999, run concrete
`sylc sim` to check these two errors. `sylc check` alone accepts them.

## Transaction rules

For both sequential cells, T is the tag width. A rising edge with `valid`
and `ready` captures the operands and tag. Each instance holds one transaction
and cannot refill on the completion edge. Use pre-edge outputs to score transfers.
The host must target `kill` at this resident and must withhold its tag from reuse
until the slot is free. System reset abandons both ends of every transfer.

* **FreezeDiv** advances arithmetic only on `advance`. A low `out_ready` holds
  a completed result and identity. Kill wins even on a frozen or completion edge.
* **CountCfu** requires a host permission for the resident before the first
  command offer. The host must resolve older faults and redirects before grant.
  An in-order host may tie `permit` high if it admits only safe requests.
  [TaggedCfu](tagged_cfu.syl) instead compares a host grant tag with the
  resident tag and signals `consume` on the first command offer.
* Kill or local reset wins over the first grant on the same edge. Once
  `cmd_valid` rises, that offer and payload survive loss of permission, kill
  and local reset until `cmd_ready`. The private counter increments only on
  that transfer. Hold `respond` high for immediate replies or pulse it on or
  after command acceptance. Earlier pulses have no effect. The cell buffers
  a response until `out_ready`. Output transfer and retirement are distinct.
* Local reset clears idle or speculative state. After commitment it keeps
  the slot occupied, discards the eventual or already buffered reply, pulses
  `drained` and clears that instance's counter on drain. A host using this
  feature must abandon its own matching result wait. Otherwise apply local
  reset only to an idle instance. A kill alone preserves the promised result.
* Progress assumes eventual permission or cancellation, enabled divider
  iterations, command acceptance, response and result acceptance as applicable.
  Each CFU supports one ordered command. It has no out-of-order reply routing.

## Reproduction

From the repository root, put Syl, Icarus Verilog with vvp, Python 3 and
Yosys on PATH, or set SYLC to the absolute compiler path. Use a new output
directory. Omit `--synth` to skip Yosys. Omit `--out` to use temporary storage.

```sh
python3 -IB cpu-lab/tests/extensions/test_fx.py --seed 20261230 --synth --out /tmp/fx-run
```

The script stages source copies, tests both single-lane configurations, removes
both placements, reinstalls them and checks the LUT counts with `--synth`.
It compares Syl four-state simulation and emitted SV against arithmetic and
transaction models. A two-bit tag wraps on the free CFU while the other drains.
Random choices cover independent stalls, grants, kills and resets. The runner
injects unknown validity and twelve single-source mutations. Each mutation
must fail on the expected port at the same edge in both engines. A mutation
run stops at its first discrepancy. Outputs include stimulus, logs, source maps,
SV, a self-checking testbench and waveforms for successful runs. These are unit
tests. Host retirement and recovery require separate integration tests.
