# Syl Standard Library (`std`)

The Syl standard library consists of **25 composable hardware modules** under `examples/std`, written entirely in ordinary Syl without compiler magic. Together they provide ready-valid streaming primitives, elastic pipelines, arbiters, protocol verification contracts, AXI4/AXI4-Lite and `SimpleBus` interconnects, serial peripherals, fixed-point arithmetic, FIFOs, clock-domain crossing (CDC) synchronizers, and synthesizable memories.

## Resolving `std` & parameterizing generic payloads

Import standard library items with `use std.<package>.<name>` (for example, `use std.stream.Stream` or `use std.contract.axi.CheckedAxi4Lite`).

- **Discovery order**: Unless `--std-root <DIR>` is passed explicitly (such as `--std-root examples/std` from the repository root), `sylc` checks `SYL_STD_ROOT`, searches ancestor directories of the workspace roots and compiler executable for `share/syl/std` or `examples/std`, and otherwise loads the copy embedded inside the compiler binary.
- **Disabling implicit discovery**: Pass `--no-std` to disable automatic lookup while keeping any explicitly supplied `--std-root` paths.
- **Generic payload types (`T`)**: Stream, FIFO, arbiter, and pipeline cells accept arbitrary packed hardware types `T`—including `UInt<12>`, enums, and nested `bundle` definitions. Inside Syl code, instantiating a cell derives `T`'s packed bit width automatically from its type. When targeting a generic `T` cell directly as a top module on the CLI (`sylc instance`, `sylc sim`, or `sylc emit`), bind its packed bit count with `--param T_WIDTH=12`.

## Module directory

| Category | Modules |
| --- | --- |
| Streams, buffers & pipelines | [`bundle.syl`](bundle.syl), [`stream.syl`](stream.syl), [`skid.syl`](skid.syl), [`stage.syl`](stage.syl), [`pipeline.syl`](pipeline.syl) |
| Selection, arbitration & logic helpers | [`selection.syl`](selection.syl), [`arbiter.syl`](arbiter.syl), [`logic.syl`](logic.syl), [`pulse.syl`](pulse.syl) |
| Verification contracts & vendor boundaries | [`contract.syl`](contract.syl), [`contract/arbiter.syl`](contract/arbiter.syl), [`contract/fifo.syl`](contract/fifo.syl), [`contract/pipeline.syl`](contract/pipeline.syl), [`contract/axi.syl`](contract/axi.syl), [`assert.syl`](assert.syl), [`vendor.syl`](vendor.syl) |
| Buses & AXI interconnects | [`bus.syl`](bus.syl), [`axi.syl`](axi.syl) |
| Serial peripherals | [`uart.syl`](uart.syl), [`spi.syl`](spi.syl), [`i2c.syl`](i2c.syl) |
| Fixed-point arithmetic | [`fixed.syl`](fixed.syl) |
| FIFOs, CDC & memories | [`fifo.syl`](fifo.syl), [`cdc.syl`](cdc.syl), [`mem.syl`](mem.syl) |

---

## Streams, buffers & pipelines

- **`std.bundle` & `std.stream`** ([`bundle.syl`](bundle.syl), [`stream.syl`](stream.syl)): `std.bundle` defines value snapshots `Maybe<T>` and `ReadyValid<T>`. `std.stream.Stream<T>` defines directional `source`, `sink`, and passive `tap` interface views. Senders must hold `valid` high and `payload` stable once asserted until a rising clock edge samples `ready` high. `std.stream.FallThroughBuffer` provides a single-slot buffer with zero-cycle combinational bypass when empty.
- **`std.skid`** ([`skid.syl`](skid.syl)): `SkidBuffer<T, D>` provides a two-entry elastic buffer with fully registered upstream `ready` backpressure, breaking long combinational `ready` chains without losing throughput.
- **`std.stage` & `std.pipeline`** ([`stage.syl`](stage.syl), [`pipeline.syl`](pipeline.syl)): `Stage<T>` extends ready-valid handshaking with an explicit `cancel` signal across `source`, `sink`, and `tap` views, paired with helper maps `fire` and `moving` and stream adapters `stage_from_stream` and `stage_to_stream`. `std.pipeline` builds on `Stage<T>` with combinational and registered stage connectors (`direct_link`, `map_stage`, `stage_link`, `halt_link`, and `drop_link`) alongside two parameterized multi-cycle delay lines (`LATENCY >= 1`):
  - `Delay<T, LATENCY, D>` chains `DelayStage<T, D>` registers in lockstep across `payload`, `present`, `stall`, `flush`, `delayed`, and `valid`. `flush` overrides `stall` and invalidates every slot; sample `delayed` on advancing edges when `valid` is high and `flush` is low.
  - `ElasticDelay<T, LATENCY, D>` chains `LATENCY` independent `Stage<T>` slots so upstream bubbles compress under downstream backpressure. `stall` freezes admission and internal advancement, `cancel` retires a pending output word even while `ready` is low, and synchronous reset or `flush` masks both handshakes and clears all slots.

## Selection, arbitration & pulse helpers

- **`std.selection`** ([`selection.syl`](selection.syl)): `MatchVector<N, W>` produces a bitmask of all enabled lanes matching a search key. `MaskedOr4<W>` reduces four selected `W`-bit words across a balanced two-level OR tree (returning the chosen word for one-hot masks and zero for zero-hot masks). `SelectGrant<N, RR, D>` arbitrates `N` requesters and locks a stalled grant until acceptance, selecting low-index priority when `RR=false` or rotating round-robin priority when `RR=true`; requesters hold requests and payloads stable through acceptance.
- **`std.arbiter`** ([`arbiter.syl`](arbiter.syl)): Combinational `PriorityArbiter<N>` grants lane `0` highest priority via two's-complement least-significant-bit isolation. Clocked `RoundRobinArbiter`, `StreamPriorityArbiter`, and `StreamRoundRobinArbiter` take a clock and synchronous reset, hold a stalled winner across backpressure cycles, assert `ready` exclusively to the winning lane upon acceptance, and advance the round-robin mask only when a transfer fires. `OneHotMux<T, N>` multiplexes arbitrary `T` values (including bundles and enums) onto an internal shared `inout` bus driven by one-hot or zero grants (returning `zero<T>()` on a zero grant); when synthesizing with Yosys, run `proc; flatten; tribuf -logic` to fold the internal tri-state drivers into standard combinational mux logic.
- **`std.logic` & `std.pulse`** ([`logic.syl`](logic.syl), [`pulse.syl`](pulse.syl)): `std.logic` provides pure combinational maps (`bit_mux`, `bit_enable`, and generic `word_increment<W>`). `std.pulse` provides clocked `RisingEdgeDetector`, `FallingEdgeDetector`, combined `EdgeDetector`, and `PulseStretcher<CYCLES, CNT_W, D>` (which holds `pulse` high for `CYCLES >= 1` cycles inclusive of the trigger cycle, with `CNT_W` defaulting to a safe `clog2` width).

## Verification contracts & vendor boundaries

Protocol contract cells encode reusable handshake assertions for both dynamic simulation (`sylc test` / `syltest`) and formal verification (`sby` / `yosys-smtbmc`). Assert synchronous reset for at least one active clock edge before starting traffic; assertions sample immediately before each rising-edge state update and are masked while reset is active. In four-state simulation, drive known `0`/`1` control signals and valid payloads so comparisons evaluate deterministically.

- **`std.contract`** ([`contract.syl`](contract.syl)): Provides `StreamStable<T, D>`, passive tap monitor `StreamContract<T, D>` (`Stream<T>.tap`), and inline zero-cycle pass-through `CheckedStream<T, D>` (`Stream<T>.sink` to `Stream<T>.source`). Each cell asserts that whenever a rising edge observes `valid` high with `ready` low, `valid` remains high and `payload` remains unchanged on the following edge, while allowing the receiver to toggle `ready` freely.
- **`std.contract.arbiter`** ([`contract/arbiter.syl`](contract/arbiter.syl)): Verifies request persistence, one-hot grant validity, and stream arbitration transfers; `ArbiterContract` tracks the winning lane index explicitly even when multiple lanes carry identical payload data.
- **`std.contract.fifo`** ([`contract/fifo.syl`](contract/fifo.syl)): Provides `QueueOrder`, `SyncFifoContract`, and `StreamSyncFifoContract` to verify strict FIFO data ordering, occupancy counts, and overflow/underflow safety across accepted transfers.
- **`std.contract.pipeline`** ([`contract/pipeline.syl`](contract/pipeline.syl)): Checks `Stage<T>` payload stability, cancellation, drop links, and elastic delays. `FrozenSlotContract<T, D>` verifies clock-enabled slots where `freeze` blocks transfers in both directions while still allowing `cancel` to retire the held item (and permitting same-edge replacement when unfrozen); include any packet identity tags inside `T`.
- **`std.contract.axi`** ([`contract/axi.syl`](contract/axi.syl)): Provides passive monitor `Axi4LiteContract` and zero-cycle pass-through `CheckedAxi4Lite`, parameterized by `CHECK_MASTER` and `CHECK_SLAVE` booleans to assert initiator rules, target rules, or both simultaneously.
- **`std.assert` & `std.vendor`** ([`assert.syl`](assert.syl), [`vendor.syl`](vendor.syl)): `std.vendor` models external RTL blackboxes (`extern cell VendorReadyValidSlice` and `VendorAssertBit`) whose port/domain summaries participate in semantic capability and opaque-library checks, while `std.assert` pairs stream fire observers (`assert_pass`, `observe_stream`) with `vendor_assert_stream_fire`.

## Buses & AXI interconnects

- **`std.bus`** ([`bus.syl`](bus.syl)):
  - `Axi4Lite<ADDR_W, DATA_W>` defines `master`, `slave`, and `tap` views across all five independent `VALID`/`READY` channels (`AW`, `W`, `B`, `AR`, `R`) for 32-bit or 64-bit data buses, with `wstrb[0]` qualifying the least significant byte.
  - `SimpleBus<ADDR_W, DATA_W>` defines decoupled request and response channels (`master` and `slave` views) with exactly one response per accepted request for both reads and writes.
  - `SimpleBusDecoder<ADDR_W, DATA_W, N, D>` pairs `AddressMatch` and `AddressDecode` to route a single outstanding transaction (supporting zero-latency same-cycle target responses), selecting the **lowest matching lane index** when masked regions overlap and returning `err` on unmapped addresses.
- **`std.axi`** ([`axi.syl`](axi.syl)):
  - `Axi4<ADDR_W, DATA_W>` defines `master`, `slave`, and `tap` views for burst-capable single-implicit-ID AXI4 channels (`awlen`, `awsize`, `awburst`, `awprot`, `wlast`, `arlen`, `arsize`, `arburst`, `arprot`, `rlast`, and `wstrb[0]` for the low byte).
  - `AxiLiteTarget<ADDR_W, DATA_W, D>` bridges an `Axi4Lite<ADDR_W, DATA_W>.slave` (32- or 64-bit data) onto a `SimpleBus<ADDR_W, DATA_W>.master` using one read slot and one write slot. It accepts `AW` and `W` beats in any arrival order, serializes complete requests onto `SimpleBus`, buffers `B` and `R` responses independently, passes byte addresses unchanged, ignores `awprot`/`arprot`, and maps `SimpleBus` `err` responses to AXI `SLVERR`. Reset the downstream `SimpleBus` target together with `AxiLiteTarget` so pending responses clear in lockstep.

## Serial peripherals

- **`std.uart`** ([`uart.syl`](uart.syl)): `UartTx<CLOCKS_PER_BIT, D>` transmits 8N1 serial frames LSB-first for `1 <= CLOCKS_PER_BIT <= 65536`. Assert `start` with `data` on a rising edge while `ready` is high (`start` is ignored while busy); `tx` is registered directly on `clk`, and `ready` reasserts only after the full stop bit completes.
- **`std.spi`** ([`spi.syl`](spi.syl)): `SpiController<MODE, HALF_PERIOD, D>` executes full-duplex 8-bit MSB-first transfers across SPI modes `0..=3` (`MODE = 2 * CPOL + CPHA`) with `1 <= HALF_PERIOD <= 65536`. Hold `req_valid`, `tx_data`, and `last` stable until `req_ready`; each received byte remains valid until `rsp_ready`. Keep `last` low on multi-byte frames so `cs_n` remains asserted across inter-byte stalls with `sck` parked at its idle polarity, and set `last` high on the final byte. Synchronous reset aborts any active transfer and clears pending responses.
- **`std.i2c`** ([`i2c.syl`](i2c.syl)): Targets single-controller 7-bit I2C buses with `2 <= HALF_PERIOD <= 65536` and `HALF_PERIOD + 4 <= WAIT_LIMIT <= 16777216`:
  - `I2cController<HALF_PERIOD, WAIT_LIMIT, D>` executes byte-level `I2cOperation` commands (`Start`, `Write`, `ReadAck`, `ReadNack`, `Stop`) and returns `I2cStatus` (`Success`, `Nack`, `Timeout`, `Conflict`, `Invalid`). Wire `scl_low` and `sda_low` to open-drain pulldowns and feed external pull-up bus levels back into `scl_in` and `sda_in`. Phase timers count from synchronized bus levels to honor target clock stretching up to `WAIT_LIMIT` system clocks; on `Timeout` or `Conflict`, both open-drain drivers release immediately without emitting a `STOP` sequence.
  - `I2cRegisterController<HALF_PERIOD, WAIT_LIMIT, D>` performs complete single-byte register reads (using a repeated `START`) and writes against a 7-bit target address, automatically issuing `Stop` if the target NACKs.
  - `I2cPads` adapts `scl_low`/`sda_low` and `scl_in`/`sda_in` directly to bidirectional `inout Bit` board pins (`0` or high-Z `z`).

## Fixed-point arithmetic

- **`std.fixed`** ([`fixed.syl`](fixed.syl)): Encodes binary-point scaling directly in the type system via packed bundles `SFixed<W, F>` (wrapping `SInt<W>` with `F < W`) and `UFixed<W, F>` (wrapping `UInt<W>` with `F <= W`), representing the real value $\text{raw} / 2^F$.
- Full-precision arithmetic cells `SFixedAdd`, `UFixedAdd`, `SFixedMul`, and `UFixedMul` enforce exact output widths and fractional bit counts (`OUT_W`, `OUT_F`) at compile time.
- Format-conversion cells `SFixedRescale` and `UFixedRescale` map `(W, F)` to `(OUT_W, OUT_F)` under compile-time `ROUND_EVEN` (`ROUND_NEAREST_EVEN` vs. `ROUND_TOWARD_ZERO`) and `SATURATE` (`SATURATE_OVERFLOW` vs. `WRAP_OVERFLOW`) policies, rounding fractional bits before clamping or wrapping the integer range.

## Storage & clock-domain crossing (CDC)

- **`std.fifo`** ([`fifo.syl`](fifo.syl)):
  - `SyncFifo<T, DEPTH, ADDR_W, CNT_W, D>` exposes the oldest queued word combinationally before the clock edge (`first-word-fall-through`). `full` blocks writes and `empty` blocks reads even under simultaneous push/pop requests. Both `ADDR_W` and `CNT_W` must be at least `1`, `ADDR_W` must address `DEPTH - 1`, and `CNT_W` must represent `DEPTH` (for example, `DEPTH=6, ADDR_W=3, CNT_W=3`).
  - `AsyncFifo<T, DEPTH, ADDR_W, W_DOM, R_DOM>` crosses unrelated clock domains using Gray-coded pointers and requires a power-of-two depth `DEPTH == 2^ADDR_W` with `DEPTH >= 2`. Assert both domain synchronous resets concurrently for at least two clock edges in each domain (and flush both sides together on any restart). `full` and `empty` conservatively reflect synchronized remote pointers; in physical implementation, constrain Gray pointer skew below one source clock period and co-place two-stage synchronizer flip-flops.
  - Both FIFO cores embed static parameter validation (`CheckSyncFifo` and `CheckAsyncFifo`), which callers can also invoke explicitly at concrete call sites via `inplace CheckSyncFifo<6, 3, 3>()` or `inplace CheckAsyncFifo<8, 3>()` during `sylc check` and `sylc emit`.
- **`std.cdc`** ([`cdc.syl`](cdc.syl)): `PulseSynchronizer` transfers isolated single-cycle pulses across clock domains when input pulses are separated by at least three destination clock edges (reset both domains together to clear in-flight toggles). `ResetSynchronizer<D>` asserts reset asynchronously and deasserts an active-high synchronous `Reset<D>` cleanly after two destination rising edges.
- **`std.mem`** ([`mem.syl`](mem.syl)): Provides uninitialized synchronous and distributed RAM cells alongside `ByteMaskedRam` (where `wmask[0]` enables low byte `0`). Keep addresses in range and avoid simultaneous write/access collisions on shared addresses across asynchronous clocks. When targeting FPGA block RAM inference in Yosys, run `flatten` prior to memory inference so disabled-byte feedback paths fold cleanly into hardware byte-write enables.

## End-to-end composition example

[`examples/soc/serial_logger.syl`](../soc/serial_logger.syl) composes `StreamPriorityArbiter`, a six-entry `SyncFifo`, `UartTx`, and a host-readable circular `ByteMaskedRam` log into a complete packet-logging subsystem. Run `./scripts/check_examples.sh` from the repository root to elaborate, simulate, and (when Yosys is installed) verify FPGA block-RAM inference across the standard library and reference designs.
