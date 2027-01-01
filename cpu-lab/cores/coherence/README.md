# Two-hart data coherence

Run from the repository root with `SYLC` pointing at a built sylc (defaults to
`sylc` in PATH). The harness uses Verilator 5 and a C++17 compiler.

```sh
bash cpu-lab/tests/coherence/pair_test.sh 0x5c0de
```

## Contract

`CoherentPair` takes two physical-address, naturally aligned, little-endian
ports. On each port hold valid and payload through a ready edge. A request
is irrevocable. Fault is meaningful on completion and a faulting store has
no architectural effect. Data is right justified and zero extended. The
core supplies sign extension, including AMO.W on RV64. Size is log2 bytes.
For atomic requests, amo is the RISC-V funct5. LR reads and all others write.
SC returns zero on success and one on failure. The eight-byte reservation
granule survives eviction. SC requires the same byte address and width.
Either hart writing anywhere in the granule kills the reservation. Pulse
clear on a context switch. A valid flush cleans and invalidates the local
line and drops its reservation. Drain both ports before handoff. Reset is
shared with memory control and discards dirty data.

Each hart has one eight-byte I/S/M line. A single round-robin arbiter owns
a miss through eviction, snoop and refill. A read of a dirty remote copy
first writes it back. A writer may transfer modified ownership directly.
Read hits on the other port can pass a pending refill when the read is an
ordinary aligned doubleword. They cannot conflict because the missing
line is absent from both caches. All effects linearize at completion.
In-order issue therefore implements sequential consistency, including
acquire and release. A dirty writeback error faults the initiating access
and retains the dirty copy. Subsequent accesses can retry.

The external port is one 64-bit BusClient command at a time, ID width 8,
responses after the command edge. It requires cacheable memory with full
line permissions, exclusive to this pair. MMIO, external DMA snooping,
self-modifying code, independent reset and multiple outstanding refills
are outside this profile. Progress assumes eventual command acceptance
and a matching response. A retrying LR/SC loop may lose to competing
writers. Round-robin arbitration bounds service for held requests and
allows a noninterfered LR/SC sequence to succeed.

## Verification

The external checker applies observed operations to a byte map, checks
all returned values and every writeback against it, then drains both
caches and compares backing memory. It models no cache states. The RTL
separately asserts agreement of shared copies. The tests include directed
faults and stalled commands, 120,000 randomized operations, a ticket
uniqueness check under continuous AMO contention, and four two-hart
litmus tests across 512 delay combinations each. Message passing forbids
seeing a flag without its preceding payload. Store buffering forbids two
zero reads in this stronger SC profile. Load buffering forbids two reads
of one. Two LR/SC increments starting from the same reservation contents
cannot both succeed. These checks sample concrete executions and do not
prove all RVWMO outcomes or unbounded liveness.

## V1 cluster and V3a compatibility matrix

Run with Bash, Icarus Verilog and vvp. Set SYLC to an absolute path or use
sylc on PATH. The optional CSV path is relative to cpu-lab unless absolute.

```sh
bash cpu-lab/tests/coherence/cluster_test.sh /tmp/coherent-matrix.csv
bash cpu-lab/tests/coherence/mutation_test.sh
```

The integrated tree supplies cores/riscv, cores/inorder, packages/mul,
extensions/fx, cores/mmu, cores/privileged, cores/fp and interconnect.
The cluster instantiates two single-issue V1 harts with independent Priv,
PMP, MMU and optional FpPort units. Both harts share one physical data
address space. Each instruction port uses an immutable local ROM with
flat addressing. PC fetch protection, instruction translation, external
interrupts, coherent executable memory, a third hart and Linux SMP are
outside the tested cluster. Leave MPRV off for untranslated machine
data. Firmware can set MPRV and MPP.S for translated supervisor data.
Physical addresses must fit in 56 bits. Wider bare addresses produce access faults. All physical page-table reads use supervisor PMP permissions. The MMU
private D cache stays bypassed to ensure that both physical page walks
and translated data pass through the snooped hierarchy.

The table documents the cases run by cluster_test.sh. It emits a CSV
after checking every requested positive and negative case. The matrix
uses one 64-bit aligned memory port with eight-bit IDs, independent of
XLEN. Each adapter connects to the cluster through its real command and
response ports in the SystemVerilog testbench.

| Harts, translation | F | D | AXI4 ID | Wishbone B4 | TileLink UL |
|---|---|---|---|---|---|
| 2 × RV32IMA Sv32 | off | off | W | W | W |
| 2 × RV32IMAF Sv32 | on | off | W + S | W + S | W + S |
| 2 × RV64IMA Sv39 | off | off | W, D | W, D | W, D |
| 2 × RV64IMAF Sv39 | on | off | D + S | D + S | D + S |
| 2 × RV64IMAFD Sv39 | on | on | D + FP64 | D + FP64 | D + FP64 |

W and D in bus columns refer to word and doubleword atomics. S and FP64
exercise load, addition, store and integer readback at that precision.
Qualification here covers data-path integration. The dedicated FP suite
checks arithmetic, rounding and flags separately. D without F and D on
RV32 are rejected at elaboration by sylc sim, before choosing a bus.
RV32 AMO.D traps as an illegal instruction. AXI4 uses single-beat INCR
with independent AW/W. Wishbone uses word-addressed Classic without
RTY. TL-UL uses Get and PutFullData for line operations. These adapters
carry ordinary line transfers. Atomicity and ownership remain inside the
cluster. Widths other than 32 or 64 and inconsistent strobe geometry are
rejected by the respective adapters. A 32-bit downstream port would need
an additional width converter for this cluster.

Firmware configures PMP, satp, SFENCE.VMA, MPRV and FS. It reads mhartid
to derive two different virtual addresses that map to one physical line.
Both harts alternate AMOADD.aqrl and retrying LR/SC.aqrl increments from
-128. The checker expects 256 distinct tickets in integer profiles and
16 in floating-point profiles. It checks word sign extension, adjacent
bytes, retries, progress by each hart, invalidations and memory after
forced eviction. The integer profiles additionally exercise a read-only
page, a PMP write denial and a fenced message-passing litmus test on
different lines. The mutation script recompiles temporary copies with
a lost low byte on writeback and with reservation invalidation disabled
for hart 0. It requires the precise stale-payload and duplicate-ticket
failures after a passing baseline.

### Related V3a checks

Run the following from cpu-lab with each suite's documented dependencies.
Each row covers its own profile. Results do not transfer across rows.

| Command | Scope and boundaries |
|---|---|
| `python3 -B tests/riscv/test_v1.py --full` | V1 integer sweep across XLEN, M, C, instruction cache, prediction and dual issue. A, F and D require external services. |
| `python3 -B tests/fp/test_unit.py --iterations 10000` | FpUnit, RV32F, RV64F and RV64FD. SoftFloat arithmetic and flags comparison. |
| `python3 -B tests/fp/test_core.py` | FpV1 bare RV32IMFC single, RV64IMFC and RV64IMFDC dual. FS and CSR handling, no atomic responder. |
| `python3 -B tests/fp/test_atomic.py` | Single-hart cached RV64IMAFD SystemCore. Floating stores between LR and SC, AMOXOR to floating loads. |
| `python3 -B tests/privileged/test_stream.py` | RV64IMA SystemCore with and without FD, cached or direct, M/S/U, no C. Its local atomic adapter requires exclusive memory access. |
| `python3 -B tests/bus/test_bus.py --out /tmp/coherent-bus` | Standalone 32/64-bit bridges, explicit IDs and negative geometry checks. See [interconnect](../../interconnect/README.md). |
