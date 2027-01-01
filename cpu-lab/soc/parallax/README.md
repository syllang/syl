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
python3 -IB "$runner" normalized --pipeline 2 --limi "$LIMI" --out out/staged
python3 -IB "$runner" reference --limi "$LIMI" --out out/reference
```

* Use the default pipeline for the baseline. With a core exposing PIPE,
  --pipeline 1 registers LSU issue and --pipeline 2 also stages the
  selection and execution path. Each run records its own configuration
  in result.json. Use the corresponding output directory for device runs.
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

## Physical flow

Use Vivado 2019.2 with Artix-7 support. Source its settings64.sh and keep
sylc on PATH. Run the normalized simulation with the default divisor first.
The following part is an exploratory target. The vendor IP recipes implement
the documented ports, widths, 50 to 150 MHz clock ratio and six multiplier
stages. They are independent configurations because the pinned project
does not contain original XCI or PCB XDC files.

```sh
src="$PWD/cpu-lab/soc/parallax"
tests="$PWD/cpu-lab/tests/psoc"
work="$PWD/out"
part=xc7a200tfbg676-2
mkdir "$work/ip-run" "$work/device"
(cd "$work/ip-run" && vivado -mode batch -source "$src/ip.tcl" -tclargs "$part" &&
    bash "$tests/xsim_test.sh")
(cd "$work/device" && vivado -mode batch -source "$src/implement.tcl" \
    -tclargs "$part" "$work/ip-run" "$work/rtl")
tclsh "$tests/constraints_test.tcl" "$work/rtl" "$work/device"
```

The IP run records property reports, XCI, DCP, and an XSim check of both
vendor netlists. Device runs save synth, placement and route checkpoints,
utilization, clock, timing, route and DRC reports. A zero exit in device
mode only indicates that reports were produced. Inspect setup and hold,
unconstrained paths and pin diagnostics. The exploratory target has no
PCB timing or pin guarantees. No bitstream is generated.

For a matched board, independently confirm the exact FPGA and speed grade,
pin subset, bank voltages, SRAM access/hold requirements and board delays.
Regenerate IP for that part, then append the absolute path to the verified
board XDC as the fourth argument to implement.tcl in a fresh directory.
The IP already provides the 50 MHz constraint. Check for duplicated clocks.
The board gate checks pin assignment before placement, explicit input/output
delays, critical DRC violations and routed setup/hold slack. Review async
exceptions and pulse widths against the actual component data sheets.
Archive the constraints, tool/IP manifest, routed reports, serial number,
board revision, bitstream digest, firmware digest and timestamped duplex
serial capture together. For field comparison the monitor expects direct
TTL UART, 9600 8N1. Issue the bytes from host.hex in order after the TX
byte count in each entry's upper 24 bits. Compare the response with
expected.hex, preserving any extra bytes. Record actual memory readback
separately. Board identification, programming and capture are outside
these scripts.

## Optional upstream experiment

The direct traces above include unretired AGU outputs surviving a flush,
a full queue with an invalid head and a store response coincident with the
application of a flush snapshot. To test the hypotheses in isolation, use
fresh output directories and the same pinned inputs.

```sh
probe=cpu-lab/tests/psoc/diagnostic_test.py
python3 -IB "$probe" --limi "$LIMI" --out out/probe8
python3 -IB "$probe" --limi "$LIMI" --scala-soc "$SCALA_SOC" --out out/probe32
```

The experiment checks the number of edit sites and writes only to the
fresh directory. It uses the original board and UART with the selected
CoreNSCSCC source, an accelerated UART divisor of 256 and four changes
to the core copy. The modified build carries response state through
flush, suppresses register-zero bypass, flushes the full AGU FIFO on the
delayed flush edge and updates the wrap bit on transition to empty.
Use `--omit response`, `--omit zero`, `--omit fifo` or `--omit empty`
to exclude one change. See manifest.json for the source and experiment
digests. These runs test hypotheses about a particular program and
are excluded from the upstream baseline and performance comparisons.
