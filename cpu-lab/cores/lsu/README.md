# Ordered issue and precise bus effects

Use `cores.lsu.lsu.Lsu<SQ>` for a single foreground instruction or
`cores.lsu.queue.QueueLsu<LQ,SQ>` to buffer ordinary loads in a ring.
The wrappers share one bus engine and store queue. The tested queue depths
are LQ/SQ 1/2, 8/8 and 32/16. A ring load holds its position until its
completion is accepted. A full queue stalls admission even on a pop.

## Host contract

* The issuer selects the oldest waiting memory operation. An unresolved
  older store address or value blocks younger memory issue. Keep the
  request stable until `valid && ready` or a redirect. Give each live
  instruction a unique tag, with no reuse before retirement or flush.
* The address is in bytes. Transfer size 0/1/2 means 1/2/4 bytes. Inputs
  and results use the low bytes. The AGU classifies devices before issue.
  Size 3 and unaligned accesses complete with an error and cause no command.
* Present the checked ROB head with `head_valid` and `head_tag` until
  `consumed` for a store or device effect. A matching grant makes the
  effect irrevocable. A simultaneous flush wins before this point.
  A posted RAM store reports completion before external acknowledgement.
  Its tag is no longer used to match grants once authorized. The host may
  retire after both completion and grant. A later posted write failure
  pulses `store_error` and needs system-level handling. Devices wait for
  older posted writes and always complete after the bus response.
* `done_valid && done_ready` transfers one result, including the tag and
  synchronous fault flag. A speculative flush discards pending results
  and uncommitted stores. An authorized device preserves its result.
  Only a valid, live completion may write back, wake or update the ROB.

## Memory contract

The command address is word aligned. Mask bit zero is the lowest byte.
One transaction may be outstanding. A stalled offer remains stable until
accepted, even for a killed read. The target returns exactly one response
per handshake, on that edge or later. Keep it stable until `rsp_ready`.
`drained` indicates a killed response. Reset both peers together.
Liveness assumes eventual host readiness, checked grants or cancellation,
target acceptance and response. The host waits for `idle` at shutdown.

A load snapshots the newest matching byte of each older store. Full
coverage completes locally. Partial coverage merges the snapshot with
the external word. Store movement cannot change the snapshot. An invalid
path never issues a device command without a grant. Device reads and
writes do not use forwarding.

## Reproduction

Run from the repository root with Python 3.10+, sylc (or set SYLC),
iverilog and vvp. The effects test also uses the extensions package.
Each run writes pre-edge JSON Lines, vectors, generated RTL and a VCD.
Use distinct scratch output directories.

```sh
python3 -IB cpu-lab/tests/lsu/test_lsu.py --seed 141208 --trials 1024 --out /tmp/lsu-unit
python3 -IB cpu-lab/tests/lsu/test_queue.py --out /tmp/lsu-queues
python3 -IB cpu-lab/tests/lsu/test_effects.py --out /tmp/lsu-effects
```

The first check uses an independent byte memory. The second fills and
wraps the hardware queues. The third shares one grant between two tagged
counter CFUs and the LSU. All compare every native output against emitted
RTL at each pre-edge sample. The standalone tests supply the head and
ordered issue inputs directly. Host retirement needs separate core tests.

With `cores/parallax` and `packages/mul` installed, run the sustained
retirement regression against both Parallax configurations.

```sh
python3 -IB cpu-lab/tests/lsu/test_loop.py --out /tmp/lsu-loop
```

The eight-word program writes zero at successive addresses from
`0x807f0000`, then loops on the last store. The test varies the initial
loop count between 4 and 5 and the response delay between 1 and 19 cycles.
It checks the retiring control flow, target addresses, write data, masks,
prior ROB head grants and progress over 1400 cycles. The host can authorize
a checked RAM store before the retirement sample. The final program loop
never terminates, so the test reports outstanding grants at the observation
boundary. The separate finite tests check complete drain.

For a registered boundary after address generation, use
`cores.lsu.queue.PipedLsu<LQ,SQ>`. It adds one input slot before the queues.
A simultaneous release and replacement is allowed. Flush suppresses both
input acceptance and transfer from that slot. The downstream engine retains
its existing irrevocable obligations. Use the same port list as QueueLsu.
This choice changes issue latency and available buffering. Compare the
configurations separately.

```sh
python3 -IB cpu-lab/tests/lsu/test_pipe.py --out /tmp/lsu-pipe
```
