# Tagged copy DMA

Copy this directory into a package root as `dma/`. The only library dependency
is the Syl standard library. An installation can import `dma.dma.DmaFabric`,
or connect individual `dma.dma.DmaClient` instances to `dma.dma.DmaArbiter`.
Pass the enclosing domain as the final generic argument to each cell. Bind all
ports of the fabric and clients explicitly. The arbiter returns a one-hot grant.

## Standalone example

From the repository root with an installed `sylc`, Python 3.10+, Icarus
Verilog and Yosys on PATH, run

```sh
sylc check cpu-lab/dma --top DmaFabric --param N=3 --param RR=false --param L=3
python3 -B cpu-lab/tests/dma/dma_test.py --channels 3 --policy fixed --latency 3 --out /tmp/dma3
python3 -B cpu-lab/tests/dma/suite_test.py --out /tmp/dma-suite
```

Set `SYLC` to select a compiler for the scripts. For a downstream top
pass `--source FILE --top NAME --package-root ROOT` to the single-case
driver. Add `--fixed` if the top already binds N, RR and L. Retain the
same external signals. Replay the native example with

```sh
sylc sim cpu-lab/dma --top DmaFabric --param N=3 --param RR=false --param L=3 \
  --backend cpu-ref --stimulus /tmp/dma3/stimulus.json --vcd /tmp/dma3/replay.vcd
```

## Transfer contract

* All transfers use valid and ready at the rising clock edge. Hold a blocked
  offer and payload. Synchronous active-high reset masks transfers and
  discards descriptors and pending reads. Reset the peer at the same edge.
  Previously accepted writes can already be visible.
* A `start && ready` edge copies the descriptor into the selected channel.
  Each channel accepts only when idle. The zero-based index must be below
  `N` (1 through 255). Other indices get ready low. Source and destination
  are aligned byte addresses. Use disjoint ranges without address overflow.
  The design streams forward in four-byte increments without overlap checks.
* A descriptor copies `words` full 32-bit words. Each channel owns its
  addresses, remaining count, buffered word, direction and response timer.
  One request per channel may be outstanding. Other channels may issue
  while it waits. `req_write=0` reads and `req_write=1` writes all bytes.
  The memory must return exactly one successful response for each accepted
  operation, tagged with that channel's ID. A write also needs a response.
  No error or retry channel is provided. Do not connect a target capable of
  faults without a separately specified error handler.
* `L` (1 through 255) sets the earliest read response handshake to edge
  `t+L` after request acceptance at `t`. Earlier valid data must wait.
  Write acknowledgements may transfer from `t+1`. Replies from distinct
  channels can reorder. A reply selects its own channel independently of
  the request grant. After the final write acknowledgement, or acceptance
  of a zero-length descriptor, `done[channel]` is high for that completion
  cycle. Adjacent completions can keep it high on consecutive cycles.
* `RR=true` rotates after acceptance. Fixed priority serves the lowest
  requesting index first. Both retain the winner through request stalls.
  Progress assumes eventual request acceptance and responses. Fixed priority
  additionally needs finite higher-priority traffic for bounded service.

## Checks and evidence

The suite crosses one, two and three channels with both policies and read
latencies one and three. The default seed is 20261230. A Python memory
agent creates a legal request and response transcript from queued addresses,
including reordered returns, early offers, long stalls, invalid selectors,
zero-length work, and a coordinated reset during an outstanding read of a
65535-word descriptor. It scores against a separate bulk copy with guards.
Both engines compare all pre-edge controls and valid payloads, then post-edge
busy and completion masks. The Icarus checker reconstructs memory from
observed handshakes. Missing samples and X/Z in checked fields fail.

Each case saves vectors, a native waveform, RTL and source map, sampled
outputs, memory images and coverage. The suite also checks four invalid
parameter choices by native elaboration, replays two generic 4-LUT
netlists after Yosys `techmap`, and requires six source mutations to fail
in both engines on the same signal at the same sampling step. Mapping uses
the standard one-hot mux with internal tri-states lowered by `tribuf -logic`.
This check covers functional simulation without physical timing.
