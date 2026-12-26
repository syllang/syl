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
- Combinational `PriorityArbiter` gives lane zero highest priority.
  Both stream arbiters take a clock and synchronous reset, hold a stalled
  winner and assert ready only for the winning lane on acceptance.
  Round-robin priority rotates only on acceptance. The typed one-hot mux
  enables at most one driver on an internal bus. In Yosys use
  `proc; flatten; tribuf -logic` to lower that bus to ordinary logic.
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
- For checks at a concrete Syl call site, use
  `inplace CheckSyncFifo<6, 3, 3>()` or `inplace CheckAsyncFifo<8, 3>()`
  from `std.fifo`. Both FIFO cores include these same guards. With a
  compiler that defers generic `place` validation, the explicit form also
  checks the parameters during `sylc check` and `sylc emit`.
- `ResetSynchronizer<D>` asserts asynchronously and releases a synchronous
  active-high `Reset<D>` after two destination clock edges.
- RAM contents are uninitialized. Use in-range addresses. Avoid collisions
  across unrelated clocks. `ByteMaskedRam` maps bit zero of the write mask
  to byte zero, the low byte. Flatten before memory inference so Yosys can
  fold the disabled-byte feedback paths into write enables.

[SerialLogger](../soc/serial_logger.syl) combines two packet streams, a
six-entry FIFO, a UART and a host-accessible circular log. Run
`./scripts/check_examples.sh` to simulate it and check FPGA memory mapping
when Yosys is available.
