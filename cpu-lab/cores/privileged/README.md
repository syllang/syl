# Privilege and system integration

Run from the repository root with Syl, Icarus Verilog and Python 3. The
standalone tests only depend on the privileged cells. The two program
tests also need V1, FP, MMU, in-order and multiplier packages, LLVM
Clang/LLD with RISC-V targets, and QEMU 11.2.0 for the reference stream.

```sh
python3 -B cpu-lab/tests/privileged/test_priv.py --seed 1977
python3 -B cpu-lab/tests/privileged/test_priv.py --sweep
python3 -B cpu-lab/tests/privileged/test_negative.py
python3 -B cpu-lab/tests/privileged/test_stream.py
python3 -B cpu-lab/tests/privileged/test_doorbell.py
sylc emit --package-root cpu-lab --top SystemCore --param CACHE=true \
  --param EXT=false --param F=false --param D=false \
  cpu-lab/cores/privileged/system.syl --out /tmp/system.sv
```

Set SYLC to override sylc. CPU_LAB can point the two program tests to a
separately assembled package root. The testbench implements physical
memory, backpressure, retries and a shutdown device. The stream test
compares the same image with QEMU one instruction at a time, including
pre-instruction PC, encoding, privilege, mstatus, GPR state and ordered
trap PCs, reasons, values and destinations. Its GPR comparison starts with
QEMU's boot ROM snapshot. The program initializes each source before use.
The final device write terminates comparison.

## Retirement contract

Priv samples the oldest instruction at a rising edge. Present sys only for
a live SYSTEM candidate and supply src1 and src2 before the edge. sys_ok is
a combinational legality result, independent of commit. exception is a valid,
already prioritized synchronous fault. V1 selects PC alignment and fetch
faults before decode, then transfer alignment, data alignment and data access
or page faults. A privilege violation selects illegal instruction. V1 supplies
the instruction bits in tval on this path. ECALL cause is normalized to the
current privilege. Supply the successful retirement count for minstret.

Assert boundary at a precise interruptible PC before executing that instruction.
A permitted interrupt preempts any coincident synchronous event. Synchronous
faults take priority over CSR and xRET effects. The host must suppress
register and memory writes for interrupted or faulted candidates. SystemCore
uses V1's idle boundary with no outstanding transfers. The higher interrupt
target privilege wins first, followed by MEI, MSI, MTI, SEI, SSI, STI.
irq bits are physical levels indexed by cause number. CSR read-modify-write
uses software pending latches separately from those levels. WFI completes as
a hint. TVM, TW and TSR gate supervisor actions. U has no trap handler.

## Implemented CSR profile

| Hex addresses | Behavior |
| --- | --- |
| 300–305, 310, 340–344 | mstatus, fixed misa, exception and interrupt delegation, mie, mtvec, RV32 mstatush fixed zero, mscratch, mepc, mcause, mtval, mip |
| 100, 104–105, 140–144, 180 | Supervisor aliases, stvec, sscratch, sepc, scause, stval and satp. Sv32 for RV32, Bare or Sv39 for RV64. Unsupported RV64 modes preserve satp. |
| 106, 306, 320, B00/B02, C00–C02 | Zicntr enable gates, inhibit, 64-bit cycle and retirement counters, external time. RV32 high halves at +0x80. |
| F11–F15 | Read-only IDs. mhartid comes from the hart input. Remaining fields are zero. |
| 3A0–3A3, 3B0–3BF | 16 PMP entries. RV64 uses even config addresses only. |
| 001–003 | Optional F/D flags, rounding and fcsr. FS must be active. Successful FP writes and accrued flags mark FS dirty. |
| 7C0, 5C0 | Optional machine grant and supervisor command described below. |

The CSR sweep probes reads and writes to all 4096 addresses from all three
privileges under reset defaults. Unimplemented addresses fault. This
profile excludes H, debug mode, Smepmp, Sstc, vector state, programmable
event counters and environment configuration extensions. MISA, privilege
XLEN and little-endian operation are fixed. The compressed parameter selects
IALIGN. M is always implemented. D requires F. With the pinned Syl compiler
invalid parameters produce a generated initial configuration error, which
the negative test checks even when vvp exits successfully.

Pmp takes byte addresses, log2 access size and XWR permission bits. Packed
entry zero occupies the low bits. Match order is ascending, including
partial intersections. A partial match always fails. Unlocked M bypasses
permission checks on full matches. S/U require a matching grant. The TOR
predecessor address locks with the entry. Reserved W without R is legalized
by clearing W. Granularity is four bytes.

## SystemCore

The integrated profile is single-hart RV64IMA with optional F/D, no C,
one instruction retired at a time. SystemCore presents a physical port
with right-justified data, mem_size in log2 bytes and synchronous ready.
Retry cancels completion. The MMU uses effective data privilege including
MPRV and performs page walks with S-mode PMP checks. SFENCE.VMA invalidates
the entire TLB. FENCE.I cleans the data cache and invalidates instruction
lines. Both delay the next fetch response until maintenance finishes.
CACHE enables physical caching only in the 64 MiB window at 0x80000000.
Use naturally aligned accesses and cacheable RAM that permits full line
access and reliable maintenance writeback. Maintenance bus errors have no
architectural recovery path in this wrapper. Linux firmware handles the
unaligned RAM probe. MMIO remains uncached.

AtomicPort serializes LR/SC and AMOs with an exclusive physical memory
port. Reservation matching uses translated address and size. A failed SC
still checks store permissions. External writers, multi-hart coherence and
device AMOs are outside this wrapper's contract.

## Optional maintenance extension

For independent downstream code use [the policy installation guide](EXTENSIONS.md).

EXT adds a one-bit machine grant at 0x7C0 and a supervisor command at 0x5C0.
M may always issue the command. S requires the grant. U cannot issue it.
A committed write increments a 32-bit ticket modulo 2^32 and schedules a
global translation invalidation before the next fetch. A read returns the
previous ticket. CSRRS/CSRRC with zero source register are passive, including
the immediate forms. A trap prevents the pulse even when the decode is valid.

The extension program installs two aliases in Sv39, fills a TLB entry and
removes the corresponding PTE. A passive read preserves the cached mapping.
A write forces a fresh walk and a load page fault. With EXT disabled the
grant instruction itself faults. The checker also injects six Syl source
mutations into disposable copies, covering privilege checks, priority,
write suppression, TOR locks, partial matches and the command pulse.
