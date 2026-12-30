# Public CPU and DMA matrix

Run from the repository root with Python 3.11+, Icarus Verilog (`iverilog` and
`vvp`), an installed Syl toolchain, and the offline assembly package. Use
absolute executable paths or names from PATH. Point `SYLC_C` at a compiler
supporting native assembly and `inspect --json` binding origins. It defaults to
`SYLC` when running an integrated compiler.

```sh
cargo install --locked --offline --path cpu-lab/tools/assembly --root "$PWD/build/matrix-tools"
export ASSEMBLY="$PWD/build/matrix-tools/bin/syl-assembly"
export SYLC=sylc
python3 -IB cpu-lab/tools/matrix/run.py --out build/matrix --mutate --permutations 20
python3 -IB cpu-lab/tests/matrix/matrix_test.py build/matrix --index build/matrix-index.json
```

Use a new output directory. Both programs accept `--lab PATH` for a separate
snapshot of the common packages, cores, profiles, event library and public
oracles. Keep the snapshot and binaries unchanged throughout a run. Input
and tool hashes are saved before the first run and checked again at exit.
For a short test, pass `--candidate A --host V0` to both commands. For B or
C a smoke test can set `--permutations 0` on both commands. The audit accepts
multiple result directories for disjoint selections.

## Evidence

The runner compiles the hand wiring in `manual`, the generated top of B,
or the native bindings from C. A and C have separate package roots. B uses
`syl-assembly generate` with edited profile copies so its generated top owns
the effective parameter values. CPU cases check the shared multiplier digest.
The runner never invokes any candidate's acceptance tests.

For each host, start the interactive four-state reference simulator. Drive
each request until accepted and hold external responses when backpressured.
Record every input and every output immediately before and after the rising
edge. Build and run a SystemVerilog testbench with those inputs. Compare every
output including the post-reset state, excluding only the sample before the
first reset edge. Preserve unknown values and reject them on active controls
and payloads. CPU commits are checked against the independent Machine with
the public raw image, in age order. The issue and completion checks use
observable tokens. P0's Monitor also checks completion, wake, physical write,
squash and retirement for every accepted instruction. The independent DMA
contract validates channel ownership, address, data, latency and drain.
An additional arbiter check covers held grants, priority and round robin.

| Host | Configurations | Directed observations |
| --- | --- | --- |
| V0 | 1 and 3 cycle multiplier, synchronous read, remove lane 1 ADD4 | RAW, bypass, write contention, flush and replay, independent CFU commands |
| P0 | Same changes at dispatch | Younger independent completion, dependent wakeup, dual commit, wrong-path CFU squash |
| D | 2 round-robin channels with latency 1, 3 fixed-priority channels with latency 3 | Backpressure, held read responses, overlapping clients, zero length, final memory |

Both counters execute with unequal backpressure, a same-edge response, a
delayed response and one idle local reset. The core tests do not reset a
busy external CFU. The standalone extension tests cover that protocol.

Each B/C host repeats its base configuration after other variants and
compares normalized bindings and the entire post-reset trace. Twenty seeded
declaration permutations per host recompile, simulate and compare the same
evidence. The separate audit checks C capacity, priority and rejected offers
as well. `isolation/pair.syl` instantiates both configurations together,
using the parameterized base adapter. Two independent input sequences play
simultaneously in one native simulation and every sampled output is compared
with its single-configuration run.

## Replay and faults

`summary.json` contains all attempted runs including failures.
`endpoint.json` stores source hashes and the compiler command arguments for
each package. With the recorded paths still present, run
`[compiler, "sim", *args, "--interactive"]` for black-box verification.
`native.jsonl` and `rtl/sv.jsonl` contain raw samples. The generated testbench,
RTL, source map and logs are beside them. To rerun a saved RTL stimulus,
change to the run's `rtl` directory and run the following commands.

```sh
iverilog -g2012 -s bench -o replay -f filelist.f bench.sv
vvp replay
```

`--mutate` injects duplicate hardware drivers into disposable copies of the
real Syl tops and checks the diagnostic code and both source sites.
Other mutations operate on source maps, captured pin samples and event
streams. They include incorrect write data, dropped retirement, swapped
same-edge commits when present, a duplicate DMA write, truncated reference
and DUT streams, first and subsequent progress timeouts, an unknown control,
a one-cycle early or late product and a missing P0 wake. Each requires its
specified failure kind and first site. The audit independently recomputes
the architectural and bus checks, verifies every replayable fault and checks
driver diagnostics. It can run offline without a compiler. Hidden evaluation,
synthesis, tooling installation and product-level tests are separate gates.

Pass `--deltas build/differences.json` to the audit for cross-candidate pin
differences, including invalid payloads. Two implementations can expose
different values on `mul_tag` while `mul_done` is low.

## Circuit-level negative controls

Run these after the matrix. They require Icarus and the saved run directories.

```sh
python3 -IB cpu-lab/tests/matrix/rtl_mutation_test.py build/matrix --out build/rtl-faults
```

Every host first recompiles the unmodified control and checks it against
the original samples. A fresh copy of the generated RTL is built for each
fault. All inputs are replayed from the original testbench. The checks
consume both new edge samples directly from Icarus.

* Cut or add a physical slot in the multiplier pipeline while advertising
  three cycles to the host. Require the independent pending-token check
  to catch the early completion or the absent completion on its due edge.
* Drive the multiplication issue indication to X, suppress a real commit,
  and remove one P0 wake in the host's output logic. Check the unknown
  control and wake at the affected edge, and the first unmatched retirement
  through the independent ISA stream.
* Insert registers at the DMA boundary to replay an accepted write while
  its ID is still outstanding. Separately drive request valid to X.

The result directory keeps modified Verilog, compiler and simulator
commands, sampled outputs, verdicts and event failure prefixes. There are
four V0, five P0 and two DMA faults per candidate.
