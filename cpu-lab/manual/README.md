# A · Hand-wired execution and DMA

## Installed SDK

Use a new directory for the project. Replace the SDK path below with
the installation prefix. The immutable host directories remain linked to
the installed SDK. Edit `manual/bindings` and `extensions` in the project.

```sh
sdk=/absolute/path/to/sdk
work=$(mktemp -d)/project
python3 "$sdk/install.py" init A "$work"
cd "$work"
export SYLC="$sdk/bin/sylc"
"$SYLC" check --package-root manual --package-root . cores/inorder/v0.syl --top V0 --param LATENCY=3
"$SYLC" check --package-root manual --package-root . cores/ooo/p0.syl --top P0 --param LATENCY=3
"$SYLC" check --package-root manual --package-root . manual/bindings/d.syl --top DmaTop --param N=3
"$SYLC" emit --package-root manual --package-root . cores/ooo/p0.syl --top P0 \
    --param ADD0=false --param ADD1=true --source-map p0.json --out p0.sv
```

The first root provides `bindings.v0` and `bindings.p0`. The second
provides the dependencies. Change the RV32 match in `manual/bindings/v0.syl`
or the matching map in `extensions/fx.syl`. For LA32R use
`manual/bindings/p0.syl`'s `p_extension` map. It returns 0 for no
match, then 1 through 5 for ADD4, division, CFU0, CFU1 and MUL.W.
Keep patterns disjoint from the base ISA and from one another.
Removing ADD0 and keeping ADD1 routes a lone head ADD4 to the second
installation. Disabling both removes the packed arithmetic.
For DMA adjust N, RR and L at `DmaTop`.

## Repository tests

The public entry points are ordinary Syl cells. Run the following from the
repository root with Python 3.10+, Icarus Verilog (`iverilog`, `vvp`) and a
built `sylc`. Use a fresh output directory. The closed-loop suite uses the
public independent ISA and memory models in [oracle](../tests/oracle) and the
[events](../events) format.

```sh
export SYLC="$PWD/target/release/sylc"
out=$(mktemp -d)
python3 -IB cpu-lab/tests/manual/edges_test.py --out "$out"
python3 -IB cpu-lab/tests/manual/manual_test.py --out "$out" --faults
```

Add `--top V0`, `--top P0` or `--top DmaTop` to the second command to run
one host. Each case stages a private package root at `$out/<case>/src`.
It contains the selected binding and the shared sources touched by its
domain. The tests never generate a Syl top or search another candidate's
package. For example, replay the three-cycle multiplier case with

```sh
cd "$out/V0-1"
"$SYLC" sim --package-root src src/cores/inorder/v0.syl --top V0 \
    --param LATENCY=3 --stimulus stimulus.json --vcd replay.vcd
iverilog -g2012 -s bench -o replay.vvp design.sv bench_test.sv
vvp replay.vvp
```

To check technology-independent synthesis, use Yosys with the slang
plugin after the full run. This checks the netlist before technology
mapping or place and route.

```sh
for dir in "$out"/*-[0-9]; do
    case_name=$(basename "$dir")
    top=${case_name%-*}
    (cd "$dir" && yosys -m slang -p \
        "read_slang --top $top -j 1 -D SYNTHESIS design.sv; synth -top $top -noabc; check -assert; stat" > synth.log) || exit 1
done
```

## Wiring and change inventory

| Shared host / public top | Hand edits | Observable effect |
|---|---|---|
| [V0](../cores/inorder/v0.syl) | [V0Units](bindings/v0.syl) decodes long operations and enables two independent ADD4 datapaths. It demultiplexes the issue and selects returning tags by completion. | The host allows one unfinished long operation. Either ADD4 lane can be removed at elaboration. The host decides dispatch, retirement and the single write port. |
| [P0](../cores/ooo/p0.syl) | [P0Execute](bindings/p0.syl) places the long units and registers the scalar/ADD4 result. It wires backpressure to the losing responders. | Priority is multiply, divide, counter 0, counter 1, then scalar. Independent instructions can pass a waiting dependent. ADD0 and ADD1 here control **dispatch** eligibility. One ADD4 datapath serves the single issue port. |
| [DmaTop](bindings/d.syl) | Explicitly decode start and response IDs, instantiate N [clients](../dma/dma.syl), feed the arbiter, and multiplex ID, address, direction and data. | Grant qualifies acceptance, while the response ID routes an acknowledgement even when the current grant changes. |

* Both CPU bindings thread `LATENCY` into the same
  [KillableMulLo](../packages/mul/killable_mul_lo.syl). The host passes the
  parameter unchanged. Profiles 0 and 1 change only latency from 1 to 3.
  Profile 2 also selects a synchronous read and removes ADD1.
  Profile 3 removes ADD0 while keeping ADD1 with combinational reads.
* Each CPU separately wires [FreezeDiv and two CountCfu instances](../extensions/fx.syl).
  CFU permission depends on the host issuing only at the retirement head.
  The two counters have separate command, response and local reset pins.
  The P0 host suite asserts local reset only when idle. Boundary tests cover
  V0 cancellation before command, retry and drainage after command.
* The DMA profiles select two round-robin clients at minimum read latency
  one, then three fixed-priority clients at latency three. No CPU sources
  enter the DMA package. Progress assumes the external memory eventually
  accepts each offer and returns one matching response.
* Adding a new operation by hand requires editing each applicable decode,
  placement and return path. A new resource or effect can require host
  scheduling changes too. These explicit edits form the cost baseline.

## Reading a run

Cycle zero clocks a synchronous reset. Subsequent even-numbered stimulus
steps settle inputs and check pre-edge outputs. Odd-numbered steps pulse
the clock and check post-edge outputs. The two engines compare every port,
including invalid payloads, after reset. Unknown bits fail. The ten-word CPU
programs use straight-line fetch and initialized source registers. V0's
next PC is inferred as PC + 4 for these instructions, and traps fail.
P0 exposes next PC directly.

* `summary.json` records the configuration, actual multiply latency and
  per-host counters or timing. `native.jsonl` captures inputs and accepted
  operations. CPU `expected.jsonl` comes from the independent stepper.
  DMA transactions are scored online against the independent copy model.
* `native.vcd`, `rtl.vcd`, `stimulus.json`, `design.sv` and `bench_test.sv`
  retain waveforms, inputs and four-state checks. Start from a commit token
  or DMA channel, locate its pre-edge result, then look up the signal's
  module and source span in `map.json`. The map records the exact staged
  file hashes. The emitted SV also carries source comments.
* `--faults` changes a private binding copy. Scalar carry in place of
  per-byte addition must fail both CPU traces first at PC 16 in the GPR
  field. The comparison replays the saved `first/` prefix. Shifting DMA
  destinations by four must fail the address check. Fault cases retain
  the mutated source, stimulus and `fault.json`. Only normal cases write
  the two waveforms.
* The two timing faults change only the internal pipeline in a private
  multiplier copy. Both hosts still request latency three. A two-stage
  implementation must fail at issue + 2, and a four-stage implementation
  at issue + 3, before the delayed result can arrive.

## V11 execution binding

Install both `manual/bindings/v11.syl` and `manual/bindings/v0.syl` for V11.
The V11 entry point forwards every parameter and port to V0Units. V0
still uses only its original binding. V11 branch and memory encodings
remain specific to the V11 host.

Run from a complete CPU lab checkout with a fresh output directory.
The optional last command requires a compiler with C assembly support
and installed `profiles/c`. It checks the C port names, widths and
pre-edge and post-edge values against the manual run.

```sh
sylc check --package-root manual --package-root . --top V11 --param LATENCY=3 cores/inorder/v11.syl
python3 -IB tests/manual/edges_test.py --out /tmp/manual-edges
python3 -IB tests/manual/edges_test.py --out /tmp/manual-compare --compare-c
```
