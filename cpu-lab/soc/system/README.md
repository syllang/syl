# Shared memory system

Build from the repository root with an installed Syl compiler. Python 3.10+
handles the build and checks using the standard library. The test driver also
uses Icarus Verilog and vvp. Set `SYLC` to override the compiler. Use fresh
output directories.

```sh
python3 -IB cpu-lab/soc/system/build.py --host v11 --out /tmp/system-build
(cd /tmp/system-build && iverilog -g2012 -s System -o system -f filelist.f)
python3 -IB cpu-lab/tests/system/system_test.py --out /tmp/system-run
python3 -IB cpu-lab/tests/system/system_test.py --host p --seed 17 --no-add4 --out /tmp/system-alt
python3 -IB cpu-lab/tests/system/replay_test.py /tmp/system-run/v11 --out /tmp/play
python3 -IB cpu-lab/tests/system/replay_test.py /tmp/system-run/v11 --out /tmp/flip --inject
```

Both build and test accept `--lab PATH` for an installed cpu-lab tree.
The tree supplies `cores/inorder`, `cores/ooo`, `cores/lsu`, `packages`,
`extensions`, `interconnect`, `dma` and `soc/system`. Tests also use `events`
and `tests/oracle`. The examples above use the development baseline
`manual`. In a single-route SDK, pass `--lab PROJECT --bindings PATH`
to the build and system test. PATH must contain the selected installation's
`bindings/{v0,v11,p0,extra,d}.syl`. All host declarations are checked
even if only one is selected. `--no-add4` disables both installation points
and removes ADD4 from the test image. The test exercises the resulting
configuration. Package installation and extension removal diagnostics are
separate checks.

## Hardware boundary

The top `System` in `system.sv` consists entirely of wires between two
Syl tops. Plain `Clock` in the cores and `Clock<D>` on the board have
distinct Syl types. They share one physical rising edge and one synchronous
active-high reset. The build emits both sets of modules with their source
maps. Duplicate filenames from the shared standard library must have
identical contents. `filelist.f` orders the modules. `rtl.json` binds the
bundle to their SHA-256 digests.

| Host | KIND | Instruction stream | Data path |
|---|---:|---|---|
| v0 | 0 | RV32 arithmetic, multiplier and ADD4 | Instruction reads only |
| p0 | 1 | LA32R arithmetic, multiplier, ADD4 and branch | Instruction reads only |
| v11 | 2 | RV32 with conditional branch | Tagged LSU requests |
| p | 3 | LA32R with branch | Ordered LSU requests, checked against architectural stores |

`SystemHost` fetches one aligned instruction at a time through port A,
ID 255. A fetched word stays valid until the core accepts it. The adapter
waits for retirement before fetching the reported next PC. It starts after
reset using `boot_pc` and raises `halted` on retirement reaching `stop_pc`
(exclusive). Keep both inputs stable. A fetch failure or trap raises
`fault`. This setup measures functional system behavior with serialized
dispatch. Use the core suites for dual issue, speculative work and throughput.

Port A is reserved for data accesses during execution. The V11 ID comes
from its memory port. P uses ID 254 and a single outstanding request.
Only accesses in the high, ordered address aperture are supported for P.
This keeps a posted store from competing with a subsequent fetch. P checks
the address, strobe and data at retirement against the accepted write.

`BoardIo` instantiates the selected `bindings.d.DmaTop` on master B.
The board fixes two channels with private descriptors, round-robin
arbitration and minimum read latency three. Standalone profile defaults
do not change this contract. See [the transfer contract](../../dma/README.md).
A response error raises sticky `dma_error` and inhibits new DMA commands.
Recover with a coordinated reset. The board uses two single-command
bridges, a shared AXI fabric and one target. Both masters can have accepted
operations at once. AXI ID extension and arbitration are internal. The
exposed command and response pins are observations of the processor bus.

* Two 4 MiB SRAM banks begin at `0x80000000` and `0x80400000`.
  A transfer occurs on `ram_valid && ram_ready`. The bank selects the base.
  Add `4 * ram_word` to obtain the byte address. Supply read data or error
  on the transfer edge. Writes use the four byte enables in `ram_mask`.
* UART data at `0xbfd00000` uses independent transmit and receive handshakes.
  Status at offset four exposes transmit readiness and receive validity.
  SRAM arrays and UART peers are external. The tests supply their pin-level
  behavior and consume each UART byte exactly once.

## Evidence

The native driver first settles the board's registered CPU response and
address. It forwards every wire, including the candidate ID while invalid,
then settles the processor and board again. It checks the registered boundary
for combinational dependencies before applying the same edge to both
processes. The Icarus run drives the wired top using only external inputs.
It compares pre-edge controls and valid payloads and post-edge completion,
halt and error state. X/Z in a checked value fails.

Each host directory records the image, seed, source digests, two source
maps, external vectors, raw pin samples, VCD, physical transaction history,
final memory and UART output. The Q reference runs a fixed-length program
independently. All fetch addresses, retirement effects and next PCs are
checked. Bus monitors check request IDs, memory responses and drain.
The DMA oracle validates each accepted descriptor and every beat.
The device model applies physical writes to memory only on handshake.
The final memory comparison includes guards and both banks. The serial
test waits three cycles per offered byte before accepting it.

The ordered device path can send an authorized write before its instruction
retires. `actual.jsonl` records that edge as a debug transaction and the
logical store in the retirement event. The separate `transactions.json`
records acceptance, physical effect and response cycles. The tests match
these explicitly. They do not treat these writes as post-retirement store
queue departures.

Replay verifies the saved RTL digests and transcript length. With
`--inject` it flips a single bit of the first instruction at the actual
SRAM read handshake. Success requires the first mismatch to be the CPU's
response data on its exact return edge. A compiler error or a later
architectural mismatch fails that check.

To check the selected DMA binding independently, rerun the board with the
captured processor and external pins. Use the same compiler, lab and binding
root used to produce the system run. For example, from the initialized
project, with `BINDINGS` pointing to that root, run

```sh
python3 -IB tests/system/binding_test.py /tmp/system-run/v11 \
  --lab "$PWD" --bindings "$BINDINGS" --out /tmp/binding-check
```

The test checks the delivered source digest and the unmodified board trace.
It then flips one bit at the response connection inside an isolated copy
of `bindings/d.syl`. The first accepted DMA write must change exactly that
bit, with the same address, owner and timing. `detected.json` records both
build digests and the first changed transfer. A disconnected binding, a
different source or a failure to compile the mutation fails this check.

## Two memory environments

Use the installed C profile by default, or pass the binding path explicitly.
Repeat for `--host v11`. A saved run needs only Python, iverilog and vvp.

```sh
python3 -IB cpu-lab/tests/system/memory_test.py --host p --out /tmp/mem-p
python3 -IB cpu-lab/tests/system/memory_test.py --replay /tmp/mem-p/local --out /tmp/mem-local
python3 -IB cpu-lab/tests/system/memory_test.py --replay /tmp/mem-p/sram --out /tmp/mem-sram
python3 -IB cpu-lab/tests/system/memory_test.py --replay /tmp/mem-p/sram --out /tmp/mem-bad --inject
```

The generated system runs against a synchronous 8 MiB array and then two
asynchronous 4 MiB chips. The latter have separate enables, byte strobes
and a shared data bus. Both are simulation models with deterministic wait
states. They drive actual RTL read data and acceptance. Physical timing
and board constraints are outside this test. Each directory captures the
initial images, HDL, pin history and transactions. Replay verifies the
capture digests and checks the resulting memory, including untouched guard
words. Injection reverses write lanes and must fail at the first load
from 0x80000000.

Both hosts exercise byte and halfword writes, a skipped RX read, blocked
RX and TX, status and invalid writes while DMA spans the bank boundary.
The system error bit combines decode and slave errors. Dedicated bus
tests check the distinction.

## Instruction boundary

SystemHost treats an attempted fetch anywhere in 0xbfd00000..0xbfd003ff
as a local fetch error. The host asserts sticky `fault` on the next edge
without issuing a command. Reset clears the error. Data operations still
go through BoardIo. The full memory test keeps RX valid during forbidden
boots and checks zero device handshakes. It also sends data writes to
the last word of the window and fetches just outside each boundary.

The supported relative branches cannot reach UART from either mapped
SRAM. The isolated host test supplies one instruction at UART minus eight
from a controlled responder. It checks the real branch retirement and
the absence of a second fetch. Run it in the generated system directory
with LAB set to the absolute cpu-lab path. For V11 omit `+la`.

```sh
iverilog -g2012 -s branch_test -o branch -f filelist.f "$LAB/tests/system/branch_test.sv"
vvp branch +la
```
