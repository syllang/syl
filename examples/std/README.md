# Syl standard library 1.0

Import a declaration with `use std.<package>.<name>` and pass
`--std-root examples/std` to sylc. A payload parameter `T` takes a hardware
type such as `UInt<12>`, an enum or a bundle. When simulating the generic
cell itself, specify the packed bit count with `--param T_WIDTH=12`.
Instantiating the cell in Syl derives that width from the type.

## Transfers

- `std.bundle` defines `Maybe<T>` and `ReadyValid<T>` snapshots.
  `std.stream.Stream<T>` provides source, sink and tap views. Hold valid
  and payload stable until the rising edge with ready high.
- `std.stream.FallThroughBuffer` bypasses an empty slot.
  `std.skid.SkidBuffer` has two slots and registered backpressure.
  `std.stage` defines cancellable endpoints and stream adapters.
  `std.pipeline` contains the links between stages.
- The priority arbiters are combinational. Lane zero wins ties, and
  higher-priority arrivals can preempt a waiting request. The round-robin
  arbiters lock a stalled winner and rotate only on acceptance. A stream
  arbiter asserts ready only for the winning lane when downstream is ready.
- `std.bus.Axi4Lite` exposes five independent channels with 32- or 64-bit data.
  `SimpleBus` separates request and response handshakes. The decoder supports
  one outstanding transfer, including a same-cycle response, and selects the
  lowest matching masked base address. Unmapped accesses return an error.

## Storage and clock domains

- `SyncFifo<T, DEPTH, ADDR_W, CNT_W, D>` presents the oldest word before the
  edge. Full blocks writes and empty blocks reads, including simultaneous
  requests. Both widths must be positive, the address must fit `DEPTH - 1`,
  and the count must fit `DEPTH`. For six entries use `6, 3, 3`.
- `AsyncFifo<T, DEPTH, ADDR_W, W_DOM, R_DOM>` requires `DEPTH == 2^ADDR_W`
  with at least two entries. Assert both synchronous resets together for
  at least two edges in each domain. Flush both sides on any restart.
  Full and empty reflect delayed remote pointers. Constrain Gray bus skew
  to less than a source period and place each register pair together.
  Digital simulation checks latency and order only.
- RAM contents are uninitialized. Use in-range addresses. Avoid collisions
  across unrelated clocks. `ByteMaskedRam` maps bit zero of the write mask
  to byte zero, the low byte. Flatten before memory inference so Yosys can
  fold the disabled-byte feedback paths into write enables.

[SerialLogger](../soc/serial_logger.syl) combines two packet streams, a
six-entry FIFO, a UART and a host-accessible circular log. Run
`./scripts/check_examples.sh` to simulate it and check FPGA memory mapping
when Yosys is available.
