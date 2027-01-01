# Local proofs and four-state witness replay

From the repository root with Python 3.10+, Syl, Yosys with ABC, SymbiYosys,
Bitwuzla and Icarus (including vvp) on PATH, choose a new directory.

```sh
python3 -IB cpu-lab/tests/formal/formal_test.py --out /tmp/syl-proof --seed 296999
```

Use `--sylc /path/to/sylc` for another binary. The tests need the protocol,
multiplier and extension packages plus the public Python oracle in
`cpu-lab/tests/oracle`. For a staged build `--src` points at a copy of
`cpu-lab` containing those inputs and `formal/pair.syl`. The runner copies
sources before changing anything. It emits SV from each Syl instance. Inspect
`summary.json` for source hashes, status, cover lines, first differences and
the starting edge of each replay. Edge numbers in samples are zero-based.

## Queue contract

EffectPair is a two-entry queue with one speculative read and one store.
It reserves distinct two-bit IDs, including across cancellations after issue.
Both slots use the package EffectPort. They share a command bus with a lock
on a blocked offer, one grant input and one response bus. Independent sinks
accept load writeback and store acknowledgement. Command and response data
are four bits. A store becomes irrevocable when a matching grant is consumed.
The host must supply a safe grant. This proof covers neither address ordering
nor the host's decision to grant. The peer must not replay stale responses
or grants after the ID has been released.

The monitor uses separate permission, transfer, response and completion
obligations per slot. It checks mutual exclusion, ownership, readiness, data
and token identity, grant consumption exactly once, stable offers, same-edge
response acceptance, and suppression of killed load writeback. It keeps every
committed store until its response and acknowledgement. There is no timeout
on a killed read. A cover holds a killed read through four store completions
with alternating IDs 2 and 3 before draining it. Other witnesses exercise
a blocked attempt to reuse a live ID, simultaneous completions, a zero-latency
store response, a flush during a held write, and both recovery paths.

## Scope of results

* ABC PDR checks safety for arbitrarily many edges of the indicated hardware
  after a single initial synchronous reset. There are no constraints on
  command backpressure, traffic, response delay or ID values in these proofs.
  An environment that never responds can block forever.
* Two conditional recovery assertions start at any reachable state. Keep
  admissions off and both sinks and the command bus ready. With a squash,
  serve a pending load response on edge one and store response on edge two,
  then allow edge three to finish the acknowledgement. Without a squash,
  release a held offer, grant and serve the load, then grant and serve the
  store, then accept the final completion. These are sufficient three- and
  four-edge service windows. They establish recoverability under those inputs.
* Separate PDR runs check KillableMulLo at 32 bits and latency 1, 3 and 6,
  including token, product, advancement, stall, flush and kill. CountCfu
  uses two-bit tags and full 32-bit arguments and counters. The monitor
  checks cancellation before permission, irreversible offers, response
  timing, payload, count and reset drain. These are unit results. They do
  not establish ISA retirement or whole-core correctness.
* Cover uses SMTBMC and Bitwuzla with depth 22. Queue cover presents only consumable grants and responses. Multiplier **cover**
  restricts requests to IDs absent from all occupied stages, allowing replay
  with the public host model. Each cover must have a witness. Depth-10 BMC
  must find assertion failures for five source mutations in separate copies.
  They remove ID exclusion, unlock a stalled command, resurrect reads, drop
  stores or duplicate commands. Error exits without a witness fail the run.
* Solver results are two-state. Replay decodes Yosys witnesses and drives the
  same inputs before and after each rising edge in native Syl and Icarus.
  Only the first uninitialized pre-reset comparison is omitted. A separate
  Python queue model scores active payloads and control. The public Mul and
  Cfu scoreboards check transfers and final drain. Random tails add 512
  cycles per positive instance. The queue drives X on inactive payloads and
  requires detection of an X in an active command in a final negative probe.

For each mutation inspect `bmc/engine_0/trace.yw` and `trace.vcd`, then
`samples.jsonl` and `replay.vcd`. From its output directory, replay native
steps with `sylc --package-root . sim formal/pair.syl --top EffectPair --interactive < requests.jsonl`.
Run `iverilog -g2012 -s Replay -o rtl.vvp dut.sv replay_test.sv && vvp rtl.vvp`
for RTL. The runner requires the independent model to reject every mutant
in both simulators.
