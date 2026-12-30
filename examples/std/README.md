# Syl standard library

Import a declaration with `use std.<package>.<name>`. From the repository root, pass
`--std-root examples/std` to `sylc` to select this directory explicitly. Without an explicit
standard library root, `sylc` checks `SYL_STD_ROOT`, searches ancestor directories of
workspace roots and the compiler executable for `share/syl/std` or `examples/std`, and falls
back to the embedded standard library.

Use `--no-std` to disable implicit discovery while keeping any explicit roots.

A payload parameter `T` takes a hardware type such as `UInt<12>`, an enum or a bundle. When
simulating a generic cell directly, specify the packed bit count with `--param T_WIDTH=12`.
Instantiating the cell in Syl derives that width from the type.

## Transfers and pipelines

- `std.bundle` defines `Maybe<T>` and `ReadyValid<T>` snapshots. `std.stream.Stream<T>`
  provides `source`, `sink` and `tap` views. Hold `valid` and `payload` stable until the
  rising edge with `ready` high.
- `std.stream.FallThroughBuffer` bypasses an empty slot. `std.skid.SkidBuffer` has two slots
  and registered backpressure.
- `std.selection.MatchVector<N,W>` returns all enabled lanes matching the key.
  `MaskedOr4<W>` combines four selected words in two OR levels. One-hot
  selects a single word and zero-hot returns zero. `SelectGrant<N,RR,D>`
  holds a stalled grant, using low-index priority or round-robin when RR
  is true. Hold requests and payloads through acceptance.
- Combinational `PriorityArbiter` gives lane zero highest priority. Both stream arbiters take
  a clock and synchronous reset, hold a stalled winner and assert `ready` only for the winning
  lane on acceptance. Round-robin priority rotates only on acceptance. Drive `OneHotMux` with
  a one-hot or zero grant. Each asserted grant bit enables a separate driver on the shared
  bus. A zero grant returns `zero<T>()`. In Yosys use `proc; flatten; tribuf -logic` to lower
  that bus to ordinary logic.
- `std.stage` in [stage.syl](stage.syl) defines `Stage<T>` with `payload`, `valid`, `ready`
  and `cancel` signals across `source`, `sink` and `tap` views, helper maps `fire` and
  `moving`, and stream adapters `stage_from_stream` and `stage_to_stream`.
- `std.pipeline` in [pipeline.syl](pipeline.syl) provides combinational and registered stage
  links (`direct_link`, `map_stage`, `stage_link`, `halt_link` and `drop_link`) together with
  typed delay cells.
- `Delay<T, LATENCY, D>` builds a lockstep pipeline from `DelayStage<T, D>` with exactly
  `LATENCY` (`LATENCY >= 1`) advancing edges across `payload`, `present`, `stall`, `flush`,
  `delayed` and `valid`. `flush` takes priority over `stall` and invalidates the slot. Sample
  `delayed` on an advancing edge when `valid` is high and `flush` is low.
- `ElasticDelay<T, LATENCY, D>` builds a `Stage<T>` pipeline of `LATENCY >= 1` slots where
  each stage holds its own valid bit so earlier bubbles can fill under backpressure. `stall`
  stops admission and internal motion, a pending output stays valid until accepted or
  cancelled, `cancel` retires that output even without `ready`, and synchronous reset or
  `flush` masks both handshakes and clears every slot.

## Verification contracts

- `std.contract` in [contract.syl](contract.syl) provides single-clock safety checks
  `StreamStable<T, D>`, `StreamContract<T, D>` on `Stream<T>.tap`, and zero-cycle pass-through
  `CheckedStream<T, D>` from `Stream<T>.sink` to `Stream<T>.source`.
- Each cell asserts that whenever an edge samples `valid` high and `ready` low, `valid` stays
  high and `payload` stays constant until acceptance. The receiver may change `ready` freely
  or stall indefinitely.
- Apply synchronous reset for at least one edge before traffic. Assertions sample before each
  rising-edge state update and are masked during reset. Drive known controls and valid
  payloads because `X` or `Z` can make comparisons inconclusive in four-state simulation.
  These cells make no formal assumptions.

Related safety checks are available in four subpackages.

- [`std.contract.arbiter`](contract/arbiter.syl) checks request persistence, grant validity
  and stream transfers. Use `ArbiterContract` to observe the winning lane when two lanes carry
  the same data.
- [`std.contract.fifo`](contract/fifo.syl) provides `QueueOrder`, `SyncFifoContract` and
  `StreamSyncFifoContract` for accepted transfers and queue behavior.
- [`std.contract.pipeline`](contract/pipeline.syl) checks stage stability, cancellation,
  dropping and elastic delay. `FrozenSlotContract<T, D>` checks a clock-enabled slot where
  freeze blocks transfers in both directions. Include any identity fields in `T`. Cancel
  still removes the current item while frozen. An unfrozen slot allows replacement on
  the cancellation edge.
- [`std.contract.axi`](contract/axi.syl) provides `Axi4LiteContract` for a passive tap and
  `CheckedAxi4Lite` for a zero-cycle connection. `CHECK_MASTER` and `CHECK_SLAVE` select which
  roles to assert.

## Buses and AXI

- `std.bus` in [bus.syl](bus.syl) defines `Axi4Lite<ADDR_W, DATA_W>` with `master`, `slave`
  and `tap` views across five independent `VALID` and `READY` channels with 32- or 64-bit data
  and `wstrb` bit zero qualifying the low byte.
- `std.bus.SimpleBus<ADDR_W, DATA_W>` separates request and response handshakes with `master`
  and `slave` views and one response per request, including writes.
  `SimpleBusDecoder<ADDR_W, DATA_W, N, D>` uses `AddressMatch` and `AddressDecode` to support
  one outstanding transfer, including a same-cycle response, choosing the lowest matching
  **lane index** when masked address regions overlap. An unmapped access returns `err`.
- `std.axi` in [axi.syl](axi.syl) defines `Axi4<ADDR_W, DATA_W>` with `master`, `slave` and
  `tap` views for single implicit ID AXI4 channels (`awlen`, `awsize`, `awburst`, `awprot`,
  `wlast`, `arlen`, `arsize`, `arburst`, `arprot`, `rlast` and `wstrb` bit zero for the low
  byte).
- `std.axi.AxiLiteTarget<ADDR_W, DATA_W, D>` bridges `Axi4Lite<ADDR_W, DATA_W>.slave` (32- or
  64-bit data) to `SimpleBus<ADDR_W, DATA_W>.master` with one read slot and one write slot. It
  captures `AW` and `W` in either order, serializes complete requests on `SimpleBus`, parks
  `B` and `R` independently, forwards byte addresses unchanged, ignores `awprot` and `arprot`,
  and maps `err` to `SLVERR`. Reset the target together with this bridge to discard pending
  responses.

## Serial blocks

- `std.uart.UartTx<CLOCKS_PER_BIT, D>` in [uart.syl](uart.syl) sends 8N1 bytes LSB first with
  `1 <= CLOCKS_PER_BIT <= 65536`. Present `start` and `data` together on an edge with `ready`
  high, and `start` is ignored while busy. All state, including `tx`, is registered on `clk`,
  and the full stop bit expires before `ready` rises again.
- `std.spi.SpiController<MODE, HALF_PERIOD, D>` in [spi.syl](spi.syl) runs full-duplex 8-bit
  MSB-first transfers for `MODE` from 0 through 3 (`2 * CPOL + CPHA`) and
  `1 <= HALF_PERIOD <= 65536`. Hold `req_valid`, `tx_data` and `last` until `req_ready`. Each
  response stays valid until `rsp_ready`. Set `last` only on the final byte of a transaction
  so `cs_n` stays low across intervening stalls with `sck` at its idle level. Synchronous
  reset aborts the transaction and discards any pending response.
- `std.i2c` in [i2c.syl](i2c.syl) provides single-controller byte-oriented
  `I2cController<HALF_PERIOD, WAIT_LIMIT, D>` (`2 <= HALF_PERIOD <= 65536` and
  `HALF_PERIOD + 4 <= WAIT_LIMIT <= 16777216`),
  `I2cRegisterController<HALF_PERIOD, WAIT_LIMIT, D>` and pin adapter `I2cPads`.
- `I2cController` accepts `I2cOperation` values (`Start`, `Write`, `ReadAck`, `ReadNack`,
  `Stop`) and reports `I2cStatus` (`Success`, `Nack`, `Timeout`, `Conflict`, `Invalid`).
  Connect `scl_low` and `sda_low` to open-drain pulldowns and feed external pull-up bus levels
  back to `scl_in` and `sda_in`. Timing starts from the synchronized bus levels across clock
  stretching, and `WAIT_LIMIT` bounds each phase in system clocks. `Timeout` and `Conflict`
  release both lines immediately, with no claim of a completed STOP. Multi-controller
  arbitration and bus-clear procedures are omitted.
- `I2cRegisterController` accesses one 8-bit register per request on a 7-bit target address,
  using a repeated START for reads and issuing `Stop` after a target `Nack`. `I2cPads` drives
  `0` or high-Z on `inout Bit` pins for boards with external pull-ups.

## Fixed-point arithmetic

- `std.fixed` in [fixed.syl](fixed.syl) defines packed bundles `SFixed<W, F>` (wrapping
  `SInt<W>` with `F < W`) and `UFixed<W, F>` (wrapping `UInt<W>` with `F <= W`). Each value
  represents `raw / 2^F`, and the binary point is part of the type.
- `SFixedAdd`, `UFixedAdd`, `SFixedMul` and `UFixedMul` keep full precision and require the
  exact output format (`OUT_W` and `OUT_F`).
- `SFixedRescale` and `UFixedRescale` convert between `(W, F)` and `(OUT_W, OUT_F)` using
  static parameters `ROUND_EVEN` (`ROUND_NEAREST_EVEN` or `ROUND_TOWARD_ZERO`) and `SATURATE`
  (`SATURATE_OVERFLOW` or `WRAP_OVERFLOW`), rounding before reducing integer range.

## Storage and clock domains

- `SyncFifo<T, DEPTH, ADDR_W, CNT_W, D>` presents the oldest word before the edge. Full blocks
  writes and empty blocks reads, including simultaneous requests. Both widths must be
  positive, the address must fit `DEPTH - 1`, and the count must fit `DEPTH`. For six entries
  use `6, 3, 3`.
- `AsyncFifo<T, DEPTH, ADDR_W, W_DOM, R_DOM>` requires `DEPTH == 2^ADDR_W` with at least two
  entries. Assert both synchronous resets together for at least two edges in each domain.
  Flush both sides on any restart. Full and empty reflect delayed remote pointers. Constrain
  Gray bus skew to less than a source period and place each register pair together. Digital
  simulation checks latency and order only.
- For checks at a concrete Syl call site, use `inplace CheckSyncFifo<6, 3, 3>()` or
  `inplace CheckAsyncFifo<8, 3>()` from `std.fifo`. Both FIFO cores include these guards. The
  explicit `inplace` form evaluates the constraints at a concrete call site during
  `sylc check` and `sylc emit`.
- In [`std.cdc`](cdc.syl), `PulseSynchronizer` needs isolated events at least three
  destination edges apart. Reset both domains together to discard pending events.
  `ResetSynchronizer<D>` asserts asynchronously and releases a synchronous active-high
  `Reset<D>` after two destination clock edges.
- The RAM cells in [`std.mem`](mem.syl) start with uninitialized contents. Use in-range
  addresses. Avoid collisions across unrelated clocks. `ByteMaskedRam` maps bit zero of the
  write mask to byte zero, the low byte. Flatten before memory inference so Yosys can fold the
  disabled-byte feedback paths into write enables.

[SerialLogger](../soc/serial_logger.syl) combines two packet streams, a six-entry FIFO, a UART
and a host-accessible circular log. From the repository root, run
`./scripts/check_examples.sh` to simulate it and check FPGA memory mapping when Yosys is
available.
