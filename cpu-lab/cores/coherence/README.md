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

## V1 cluster

Run `bash cpu-lab/tests/coherence/cluster_test.sh` with Icarus Verilog.
This requires the V1, Prefix, fx, MMU and interconnect sources in cpu-lab.
Each V1 is single-issue RV32IA or RV64IA, with an independent immutable
instruction ROM port. Data accesses pass through a per-hart MMU using
fixed effective privilege and satp inputs. The MMU's private D cache is
bypassed. Both translated data and physical page walks use the shared
MSI hierarchy. Isolate the static address space until reset. This profile
has no CSR or PMP enforcement, interrupts or trap handlers.

The program alternates AMOADD and a retrying LR/SC increment on a shared
counter initially equal to -128. The checker verifies 256 distinct
tickets, word sign extension, preserved adjacent bytes, SC retry and
progress of each hart. Both harts then force a dirty eviction. Sv32 and
Sv39 page walks, a read-only AMO trap, RV32 illegal AMO.D and RV64
doubleword operation are exercised through each of the three real
BusClient adapters. The buses carry regular line fills and writebacks.
The shared hierarchy owns atomicity.
