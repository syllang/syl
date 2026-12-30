# Parallax LA32R profile

For downstream execution units and configuration, see [EXTENSIONS.md](EXTENSIONS.md).

This core uses the instruction set and scalar widths of
[limi edf477ab](https://github.com/moinfra/limi/tree/edf477ab351a471cc0e5e1f3272b2551a2f4f9df).
`hw/spinal/parallax/CoreNSCSCC.scala` lines 322–459 select four instructions
per fetch group, one rename, dispatch and retirement per cycle, ROB16,
PRF64, one integer, branch, memory and multiply unit each. The checked-in RTL
uses LQ8/SQ8. The Scala generator selects LQ32/SQ16. Use those pairs when
comparing the two baselines.

## Running the tests

Use Python 3.11+, Icarus Verilog with SystemVerilog support, and a built
`sylc` on PATH. From the repository root, choose a new output directory.

```sh
python3 -IB cpu-lab/tests/parallax/run_test.py --work /tmp/parallax-test \
  --limi "$LIMI" --scala "$REGENERATED_SOC"
```

`LIMI` contains the pinned source tree. `REGENERATED_SOC` contains the RTL
and initialization files from the RP regeneration workflow. Omitting
`--scala` restricts upstream comparison to the committed RTL. Omitting
`--limi` runs both Syl profiles against the Python interpreter only.
For a longer test, set `--seeds 32 --length 1000`. The default seeds are
1 through 4, with 400 randomly selected operations after a directed prefix.
The interpreted input is a little-endian binary at 0x80000000. Replay an
individual program with

```sh
python3 -IB cpu-lab/tests/parallax/vm_test.py --image /tmp/parallax-test/rtl/random1.bin --steps 1000
```

The runner compiles Syl and HDL, checks every retirement and all written
bytes, and exercises four-word extraction, LRU conflicts, per-word fetch
errors, redirect drain, prediction under stalls, queue occupancy, recovery,
MUL/LSU contention and wrong-path MMIO. It also replays the canceled load
case in the native four-state simulator with pre-edge checks and saves
`drain.json`, `drain.native.log` and `drain.vcd`. In each profile,
`summary.json` records, in order, commits, cache hits, misses, peak ROB,
multiply responses, multiply/LSU collisions, issues ahead of an incomplete
head, predicted transfers, LQ and SQ peaks, discarded read replies, and
flushes with posted stores. The 32-entry LQ can have at most 16 live
instructions here because admission is bounded by the ROB.

## Instruction matrix

The rows enumerate all 41 operations recognized by
`components/decode/LA32RSimpleDecoder.scala`. Values are hexadecimal base
words with operand bits clear. The decoder bench sweeps all 131072 possible
17-bit prefixes, each with three low-field patterns. It compares validity,
exception indication, source and destination indices, write enable, immediate,
branch, multiply, memory and IDLE classes, access size and load signedness.
The interpreter independently matches the base words and checks execution.

| Mask | Operations and base words | Semantics |
| --- | --- | --- |
| ffff8000 | ADD.W 00100000, SUB.W 00110000, SLT 00120000, SLTU 00128000 | rj, rk to rd |
| ffff8000 | NOR 00140000, AND 00148000, OR 00150000, XOR 00158000 | rj, rk to rd |
| ffff8000 | SLL.W 00170000, SRL.W 00178000, SRA.W 00180000 | low five bits of rk |
| ffff8000 | MUL.W 001c0000 | low 32 product bits, six advancing edges |
| ffff8000 | SLLI.W 00408000, SRLI.W 00448000, SRAI.W 00488000 | unsigned five-bit amount |
| ffc00000 | SLTI 02000000, SLTUI 02400000, ADDI.W 02800000 | sign-extended i12, including SLTUI |
| ffc00000 | ANDI 03400000, ORI 03800000, XORI 03c00000 | zero-extended i12 |
| fe000000 | LU12I.W 14000000, PCADDU12I 1c000000 | i20 shifted left 12, optional PC addition |
| ffc00000 | LD.B 28000000, LD.H 28400000, LD.W 28800000 | sign-extended loads |
| ffc00000 | LD.BU 2a000000, LD.HU 2a400000 | unsigned loads |
| ffc00000 | ST.B 29000000, ST.H 29400000, ST.W 29800000 | low lanes of rd, effective address rj + signed i12 |
| fc000000 | JIRL 4c000000, B 50000000, BL 54000000 | rj + signed i16 × 4, or PC + split signed i26 × 4. Links to rd or r1 |
| fc000000 | BEQ 58000000, BNE 5c000000, BLT 60000000, BGE 64000000, BLTU 68000000, BGEU 6c000000 | compare rj and rd, PC + signed i16 × 4 |
| ffff8000 | IDLE 06488000 | accept all low 15-bit levels, terminal retirement |

Arithmetic wraps modulo 2^32. Register zero ignores all writes. Reset
initializes all GPR mappings to p0. The PC starts at 0x80000000.
No CSRs, privilege transitions, interrupt wakeups, floating-point, TLB,
unaligned emulation, cache maintenance or self-modifying code are supported.

## Faults and bus contract

`retire_valid` pulses once even for terminal faults. `retire_fault` is a
local code. Zero means success, 1 illegal encoding, 2 unaligned PC or
JIRL target, 3 unaligned data, 4 instruction read error, 5 synchronous
data error. A fault reports the faulting PC as next PC and writes no
register. The core stops and lets committed stores drain before `halted`.
IDLE instead reports success with PC+4. Reset restarts execution.
The reference exposes decode and execution exception flags. It lacks a
corresponding complete architectural trap and restart mechanism. Terminal
status is this core's policy. Failed posted RAM writes are an assertion
violation because the store already retired. A system requiring precise
write faults must provide a non-posted path.

Both ports present one aligned word request at a time. Hold ready low
to stall. A response is accepted from the request handshake edge onward.
Reset both peers together. `d_mask` selects byte lanes on reads and writes.
The AGU classifies effective byte addresses in [0xbfd00000, 0xc0100000]
as device space, including both endpoints per the reference
`AddressGenerationUnit.scala` range predicate. The external
UART decoder covers only the first 1 KiB. MMIO requires an irrevocable
ROB head grant, including reads. A wrong-path load to RAM may be sent and
must be drained. A posted store survives redirects after permission.

The instruction port rejects every 16-byte group overlapping the device
range, including the partial group at 0xc0100000. It raises fault 4 on
execution without starting a refill. This conservatively excludes code
at 0xc0100004 through 0xc010000f as well. The data port still classifies
individual effective byte addresses before aligning the bus request.

The two tag RAMs synchronously read the next cursor's set when changing
sets or publishing a line. Publication forwards the written tag over the
old RAM output until the next read. The four word banks synchronously read
on a hit. Refills supply the buffer directly. A redirect cancels publication
even on the last response. The fetch bench checks same-set replacement,
all four response collisions and the first group outside the device guard.
The device bench checks effective addresses, grants and bus requests under
backpressure with wrong-path loads and stores. Its byte source does not model
board routing or peripheral side effects.

## Scope and differences

This is a separate single-dispatch backend. It reuses the X multiplier
and task 14 QueueLsu. The smaller P0 and dual-dispatch tasks 12/13 are
independent designs. Here speculative and committed mapping memories,
physical ownership masks, per-slot source tags and a busy bitmap drive
oldest-ready issue. The IQ shares the ROB index. Memory operations issue
in order. The integer and branch networks share operand reads and result
selection. MUL has first writeback priority, then LSU, then arithmetic.
Unaccepted arithmetic stays in the IQ. A bad prediction retires the link
at T and restores committed state at T+1. A 28-bit generation plus four-bit
slot identifies pending execution. Flush clears the multiplier and queues,
and the LSU retains external ownership until a discarded response drains.

The ICache holds 64 sets × 2 ways × 16 bytes. The predictor uses 1024
two-bit counters and a tagged 256-entry target table, matching the default
depths in `components/bpu/BpuPlugin.scala`. The lookup and training paths
are combinational here. Transfers to PC+4 train as fall-through. A
single four-word buffer feeds dispatch. Refills use four scalar reads.
The upstream pipeline has registered BPU stages, direct-jump predecode,
a fetch FIFO, separate EU writeback paths and different memory timing.
The P2 bench uses deterministic randomized port latency. Upstream uses
the RP SRAM and interconnect model. See `cycles.csv` for ordinal, PC,
operation, each retirement cycle, delta and architectural match. These
counts cannot establish a speedup or cycle equivalence.

One difference is intentionally retained. Register SLL.W is accepted
by the reference decoder, but line 296 omits `is_sll_w` from
`shiftCtrl.valid`. In the comparison image, instruction 00170823 at
800000a0 shifts ffffffff by two. Both pinned cores write zero and flag an
exception. Syl and the interpreter produce fffffffc. The runner preserves
both unmodified traces in `upstream`, records the difference in
`comparison.json`, and rejects any other mismatch. A separate temporary
control experiment adds only that enable term to each generated decoder,
recompiles, and requires all compared architectural events to match.
The control logs and hashes are under `sll_control`. No input is modified.

## Isolating two upstream store failures

Run the following diagnostic separately. It instruments disposable copies
of the two reference cores, checks each baseline and then changes one
condition at a time. The locked inputs stay read-only.

```sh
python3 -IB cpu-lab/tests/parallax/sq_response_test.py --work /tmp/parallax-sq \
  --limi "$LIMI" --scala "$REGENERATED_SOC"
```

The eight instructions match the P3s five-iteration clear loop followed by
repeated stores. Both references lose the write response on the same edge
that restores the SQ snapshot. The trace shows slot 3, current waitRsp=1,
response next-state=0, snapshot=1, applying=1. At the next edge the
unmodified head still waits. Letting the response own waitRsp restores
progress but exposes a second failure. AGU forwarding to physical register
zero replaces stored zero with 80000018. A second diagnostic suppresses
that bypass. Check the baseline, preserve and p0 trace files and hashes
individually. This exercise only accounts for this reproducer. It establishes
neither an upstream supervisor fix nor general pipeline equivalence.

## Optional board timing experiments

`PIPE=0` retains the default issue and memory protocol. `PIPE=1` adds
the LSU input register. `PIPE=2` also splits the issue decision into
readiness, selection, operand reads, execution and acceptance. This
five-cycle schedule holds a selected instruction until acceptance. It
trades issue bandwidth for shorter combinational paths. Neither option
changes the external pins. The simulator checks both settings independently
of board clock closure. Use separate output directories.

```sh
python3 -IB cpu-lab/tests/parallax/board_test.py --pipe 1 --work /tmp/p2-reg
python3 -IB cpu-lab/tests/parallax/board_test.py --pipe 2 --work /tmp/p2-deep
```
