# Single-clock host protocols

From `cpu-lab`, use `--package-root .` and import `packages.protocol.ports.FreezeSlot`
or `packages.protocol.ports.EffectPort`. Both are synthesizable single-entry cells.
An observing instance of `packages.protocol.contract.EffectContract` accepts the
same parameters and listens to every EffectPort pin. See the
[checked instance](../../tests/protocol/effect_test.syl).

## Edge semantics

Drive all controls and IDs to known values. Sample transfers before the rising
edge and state after it. Assert synchronous reset for at least the first edge.
For Stage endpoints, `fire = valid && ready && !cancel` and
`moving = valid && (ready || cancel)`. Only fire conveys data. Neither event
implies architectural retirement.

| Path | Occupied cancellation | Stall | Flush and reset |
| --- | --- | --- | --- |
| std stage_link | Discard without accepting a replacement. If empty, cancel propagates upstream | No stall pin | No flush pin. Synchronous reset clears state at the edge. Raw outputs still describe previous state so suppress transfer accounting during reset |
| std ElasticDelay | Accept a replacement if unstalled | Block entry and internal motion. A visible output may leave by transfer or cancellation | Mask offers and admission, clear all valid bits |
| FreezeSlot | Discard. Allow replacement if unfrozen | Block both transfers. Preserve tag and data. Cancel can still empty the slot | Mask offers and admission, clear occupied state |
| std Delay | No cancel pin | Hold all stages, including output. Count only advancing edges | Flush clears valid bits even while stalled. Ignore output during reset and flush |

For FreezeSlot, `occupied` describes registered state. During freeze `down_valid`
is masked even if occupied. This is a shared enable protocol. To connect to an
unconditionally clocked stream that must hold valid across stalls, add an output
buffer outside the frozen region. `advance` can shift a bubble and is suitable
for a reservation schedule in the same enable region. `moving` includes a
targeted cancel but excludes reset and flush.

## Authorization and response

The host owns the effect port. A request takes a free slot on
`req_valid && req_ready`. Cancel targets the resident only. The host suppresses
wrong-path incoming requests and cancels any wrong-path resident. Admission
cannot coincide with freeing a busy slot. Only a matching grant to the active
token enables the first command offer, starting one edge after acquisition at
the earliest. For device reads, visible writes and CFUs the host first resolves
older hazards and exceptions or reaches the ROB head. A committed store queue
must retain its obligation until the bus completes it.

| State before edge | Condition | Action |
| --- | --- | --- |
| Awaiting grant | cancel or local reset, even with grant | Free slot, no command |
| Awaiting grant | matching grant | Pulse consume. Offer command immediately, independent of ready |
| Holding offer | command blocked | Hold valid, token and data without further grants |
| Offering | ready | Send exactly once. Accept a matching response on this edge if present |
| Sent | matching response | Capture result or discard a poisoned response |
| Answered | done_ready | Transfer the buffered result, freeing the slot |

`committed` reports the registered bus obligation, including the buffered
answer. Use `consume` to observe its first edge. Neither signal commits an
instruction. Register completion before returning it to the host. A command
requiring a result can retire only after that result arrives.

- With default parameters, cancel and local reset after the first offer preserve
  the command, response and result. The host must keep the sink alive. Local
  reset suppresses admission and does not reset the peer.
- Set `SPECULATIVE=true` only for effect-free reads. A squash after the first
  offer poisons the operation. A stalled command must still handshake and its
  matching response must be drained. `drained` pulses on that response edge.
  A squash after response capture discards the buffered result without a second
  drain. There is no completion, writeback or wakeup for a poisoned operation.
- Only shared reset may discard a bus obligation. The peer must simultaneously
  forget outstanding commands. Grants and responses carry stable IDs. A peer
  provides a single matching response per command and may respond immediately.
  It must present the response ID independently of ready. A wrong ID receives
  no acknowledgment. Do not reuse an ID while stale grants or responses exist.
  The slot interlocks reuse until the current operation has left.

## Reproduce

From the repository root, put `sylc` on PATH or set `SYLC` to its absolute
path. Use Python 3, Icarus with vvp, Yosys with ABC, SymbiYosys and Yices.
Each run creates new artifact directories.

```sh
out=$(mktemp -d)
python3 -IB cpu-lab/tests/protocol/sim_test.py "$out/sim"
python3 -IB cpu-lab/tests/protocol/negative_test.py "$out/negative"
python3 -IB cpu-lab/tests/protocol/formal_test.py "$out/formal"
```

Simulation emits reference truth tables in `edges.csv`, replayable stimuli,
both VCDs and the emitted RTL. Only the pre-reset sample at cycle zero is
ignored. Sweeps cover all combinations of empty/full, valid, ready, cancel,
stall, flush and reset on the link and frozen-slot probes. The three-stage
lockstep probe samples arbitrary watched inputs. Both effect modes sweep every
phase with absent, wrong and matching IDs, reset, local reset, cancel and both
kinds of backpressure. Random tails use seed 3078. Negative tests mutate
temporary copies and require the named assertion or unknown-condition error.

Formal runs check eight edges including reset with SMTBMC. They reuse the
generated harness with ABC PDR for unbounded safety and separately obtain
bounded cover witnesses. The harness asserts reset for the first edge and
then releases it. It places no constraints on grants or backpressure.
The results apply to the tested instances with 8-bit payloads and 3-bit
tokens where applicable. Simulation separately exercises later resets.

There is no unconditional progress guarantee. Progress of a surviving item
requires eventual grant, advancing edges, command acceptance, matching response
and a ready completion sink as applicable. Reset and flush must cease. A
sustained stall or a peer that withholds a reply can keep an obligation alive
indefinitely. The safety checks do not prove fairness or multi-ID routing.
