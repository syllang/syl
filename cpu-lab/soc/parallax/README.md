# Parallax system

The top connects the Syl Parallax core to a Syl arbiter, two external
4 MiB SRAM banks, an 8-entry UART RX FIFO and an 8N1 transmitter. The
SystemVerilog boundary handles bidirectional pins, a two-flop RX synchronizer,
asynchronous lock-loss reset and synchronous release after three CPU edges.
The clock IP takes 50 MHz and targets 150 MHz. At 9600 baud the divisor
is 15625. Clock, phase, PCB timing and metastability require separate
physical validation.

The accepted requester owns the bus until its single response. Alternate
priority resolves simultaneous requests. Transactions have six active
cycles with a three-cycle WE pulse after one setup cycle. No response
backpressure is supported. Simultaneous system reset cancels pending
responses. An external write already under way cannot be undone. Hold
reset through SRAM preload and do not reset during a physical write.

| Byte range | Behavior |
|---|---|
| 80000000..803fffff | BaseRAM, 20-bit word address |
| 80400000..807fffff | ExtRAM, 20-bit word address |
| bfd00000..bfd003ff | Data bus only. Bit 2 selects status vs data |
| Other | Error, including the rest of the AGU device range |

Use aligned byte lanes. Status bit 0 means TX ready, bit 1 means RX
available, bits 11..8 hold the RX count. Status writes and data writes
without lane 0 fault. An empty read yields zero. Busy TX stalls the
response until it can accept the byte. Frame errors and overflow set
a sticky simulation diagnostic. Physical top exposes the pin subset
only. CPLD serial strobes stay inactive.

## Reproduce

From the repository root, put sylc, Icarus Verilog, Verilator 5, Yosys
and Python 3 on PATH. Set LIMI to the extracted moinfra/limi tree at
edf477ab351a471cc0e5e1f3272b2551a2f4f9df, including supervisor_la and soc.
Use a fresh output directory for every invocation.

```sh
runner=cpu-lab/tests/psoc/run_test.py
python3 -IB "$runner" units --out out/units
python3 -IB "$runner" portable --limi "$LIMI" --out out/portable
python3 -IB "$runner" board --limi "$LIMI" --out out/board
python3 -IB "$runner" board --queues 32/16 --limi "$LIMI" --out out/large
python3 -IB "$runner" normalized --limi "$LIMI" --out out/rtl
python3 -IB "$runner" reference --limi "$LIMI" --out out/reference
```

* Portable uses the ordinary Syl multiplier. Board binds the same CPU
  interface to a six-edge signed multiplier via a separate package root.
  It reserves one operation until its response or cancellation, retaining
  a blocked result. The clock-only IP keeps running through a stall.
  Simulation uses reference/limi/mult_gen_0.sv and clock_test.sv.
  Normalized additionally specializes the RTL with Yosys for Vivado.
* The default queue depths are 8/8. Use 32/16 for the regenerated profile.
  The optional `--div 256` speeds only UART timing. The reference command
  checks source hashes and simulates the upstream 8/8 board top with
  the same pin-level SRAMs and UART protocol. It initializes the upstream
  tag RAM to zero. A retirement stall longer than 8192 cycles fails with
  ROB and store queue details. The fixed upstream RTL stalls before the
  banner in the tested environment.
* The binary is hash checked before simulation. A separate LA32R subset
  interpreter executes the unmodified image against a buffered terminal
  to predict the final contents of both zero-initialized SRAMs. The
  pin-level test sends an unknown command, uploads a program, reads it
  back, executes signed multiply and word/byte stores, checks both timer
  tokens, reads all 124 register bytes and dumps the modified word.
  The firmware's R loop uses 124 despite a shorter count in the upstream
  communication notes. No bytes are injected into the DUT's FIFO directly.
  The test checks each frame and scans both arrays after a quiet interval.
  See run.log, host.hex, expected.hex, memory.hex (nonzero words at byte
  offsets) and result.json. This is a two-state system simulation with a
  behavioral asynchronous SRAM sampled at mid-cycle, without analog delays.

## Store queue diagnostic

From the same repository root, set SCALA_SOC to the regenerated
CoreNSCSCC.v directory from reference/limi.

```sh
python3 -IB cpu-lab/tests/psoc/flush_test.py --limi "$LIMI" \
    --scala-soc "$SCALA_SOC" --out out/flush
```

This replays the **same eight instruction words** on the two upstream
builds and the two Syl queue profiles for 1400 cycles. The loop bound
is 4, 5 or 35. Each program clears N words, then continuously stores
zero to word N. Memory starts with an A5 sentinel over the watched
region. The upstream runs also record the first 3000 cycles of the
original supervisor on direct SRAM buses. Cycle 0 is the first active
CPU edge after reset. STORE records every asserted SRAM WE sample,
including multiple samples from one pulse. Results include commit PCs,
the first visible write per word, queue and flush events on the references
and the final 64 words. Trace paths are relative to the fresh output
directory, for example rtl/n5.log and syl32/n4.log.

The reference results are observations, including failures. Exit success
requires the Syl runs to progress, preserve all clear stores and retain the
surrounding sentinels. It does not certify upstream behavior. On the pinned
RTL the five-word case shows a response coincident with a flush application
while the queue head continues to wait. The firmware also stresses two
pending AGU outputs on a redirect. The diagnostic never edits upstream RTL.
