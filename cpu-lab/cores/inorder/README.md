# V0 ordered host

Run from `cpu-lab` with the manual binding, or supply another package
root containing `bindings/v0.syl` to try an independent installation.

```sh
sylc check --package-root manual cores/inorder/v0.syl --top V0 --param RF=1
python3 -B tests/inorder/v0_test.py --out /tmp/v0
```

This host consumes a stream of RV32 instructions. A source presents
`v0/pc0/insn0` and optionally the following `v1/pc1/insn1`. At each
rising edge it removes exactly `take0 + take1` instructions from the
front. Retain the unaccepted prefix, including during RF reads. Sample
outputs before the edge. Assert synchronous `rst` for one edge before
running. Hold `wb_ready`, both `cmd_ready*` and `respond*` high for a
zero-wait environment. Set `freeze`, `flush`, `local_reset*` low normally.

* ADD, SUB, ADDI and installed ADD4 can pair. Lane zero also issues MUL,
  unsigned iterative division and either counter CFU. The latter three
  extensions use custom-0, funct3 0/1/2 for ADD4/division/CFU respectively,
  funct7 0 except CFU1 uses 1. Other encodings raise a terminal illegal
  instruction event. Stop or redirect the source on a trap.
* The two ordered completion slots reserve storage at issue. A newly freed
  slot is usable on the same edge. A single architectural port grants the
  head when complete and ready. `conflict` marks simultaneous requests,
  `retire` marks the sole grant. `rd=0` suppresses writing. The younger
  result stays in the queue. Each `tag*` identifies the issued candidate,
  `mul_tag` is sampled at `mul_done`, and `token` at retirement.
* `DUAL` enables pairing. `RF=0/1` selects asynchronous/synchronous reads
  from four identical replicas. `BYPASS` allows a completed resident to
  supply either candidate. Read-old collisions have independent correction.
  `LATENCY` goes directly to the binding. Only tagged responses establish
  long-operation readiness. `ADD0/ADD1` and `CFU0/CFU1` select placements.
* `freeze` blocks issue and retirement. Independent device returns still
  fill reserved slots. `flush` discards speculative work, preserving an
  already offered CFU command through its response and retirement.
  A local CFU reset during an outstanding request raises a trap and the
  device drains any irrevocable transaction. Progress assumes eventual
  release of stalls and a response for every accepted device command.

The test uses the public ISA oracle, directed input words and a seeded
random tail. Each JSONL log starts with the configuration and source hash,
then records input and pre-edge output dictionaries. Reset edges have
empty output dictionaries.

## V11 ordered integer pipeline

`V11` reuses V0's slot format, response merge, ALU, prefix arbiter and
execution protocol. It adds a selectable late layer, a shared 4R1W
register file and the scalar LSU. It accepts the same instruction stream
and adds BEQ, BNE, LB, LH, LW, LBU, LHU, SB, SH and SW. The instruction
source must discard its remaining prefix on a retiring redirect and resume
at `next_pc`. On a trap, `next_pc` reports the faulting PC. Trap handling
and instruction fetch are external. Reset the processor and peers together.

From `cpu-lab` with Python 3, Icarus and the repository Syl toolchain:

```sh
python3 -B tests/inorder/v11_test.py --bindings-root manual --out /tmp/v11
python3 -B tests/inorder/timing_test.py --bindings-root manual --out /tmp/timing
sylc synth --package-root manual cores/inorder/v11.syl --top V11 \
  --param RF=1 --param LATENCY=3 --param LATE=true --out-dir /tmp/v11-synth
```

To change the implementation, point `--bindings-root` at an external package
root supplying `bindings/v11.syl` and `bindings/v0.syl`. The W3
`V11Units` wrapper has the same parameters and ports as `V0Units`. It
allows the C profile to reserve V11 branches and memory instructions on
both lanes without reserving them on V0. Older manual packages need the
forwarding wrapper from `manual/bindings/v11.syl`. For C use
`--bindings-root profiles/c` with the native assembly compiler.
No processor edits are needed for a
replacement obeying the same decode, operand, issue and response ports.
The supplied test runs both ADD4 placements and each placement separately.
Set `REQUIRE_ADD4=true` to reject configurations without an enabled
placement. Otherwise removing both placements restores illegal instruction
behavior. `sylc sim` evaluates the configuration guards during initialization.

### Scheduling and visibility

| Resource | When the consumer can proceed |
|---|---|
| RF read | With RF=0, immediately. With RF=1, once the registered source addresses match. ReadOld repairs a same-edge collision using the previous write, even with BYPASS=false. |
| Resident producer | Producer selects the youngest match before considering its completion. Both source ports must be available. Disabling BYPASS waits until the writer leaves. |
| Early or late integer ALU | ADD, SUB and ADDI capture results at dispatch in early mode. With LATE=true they capture operands and execute on the next unfrozen advancement. |
| Long unit | The response must carry the reservation's tag. Only the multiplier receives LATENCY. The host makes no numeric delivery predictions. |
| Two candidates | Prefix grants the younger only with the older, a free second slot, supported operation, disjoint destinations and no same-pair RAW. |
| Writeback | Each issue reserves a slot through completion and any output stalls. Only the head retires. A concurrent return may write its own slot while a different token retires. |

The processor accepts at most one outstanding long-unit command and one
ordered data operation at a time. Simple operations may issue into the
second reservation while the oldest operation waits. `reserved` reports
occupancy. `bypassed` includes explicit read-old correction. The LSU uses
ordered device mode for every address. Command and response are separate
valid/ready transfers. `cmd_addr` is word aligned. Lane bits in `cmd_mask`
and `cmd_data` identify the byte accesses. Return the eight-bit `cmd_id`
as `rsp_id`, including on errors and same-cycle responses. Only a matching
response is accepted. A failed store must have no external effect.

`irreversible` records that a device grant has been issued. Until its
retirement, flush drops the younger work and preserves this head. Local CFU
reset requires the component to drain its accepted command. A synchronous
trap suppresses all younger effects. A host must eventually supply matching
responses and release output stalls for the queue to drain.

The V11 test compares against the ISA oracle and independently checks the
command protocol, age priority, stalled slots, precise faults, canceled
multiply, cross-instance resets and redirects. It replays the resulting
traces in emitted SystemVerilog and compares every sampled output. The
timing test copies the multiplier to a temporary directory and changes its
physical depth by one in each direction while keeping the V0 host contract
at three cycles. It reports the first observable violation in each trace.

Run `python3 -B tests/inorder/route_test.py --out /tmp/v-route` (add
`--manual profiles/c --sylc sylc-c` for the C profile) to move
the secondary ADD4 to custom-1 in an isolated external binding. Both hosts
route an unmatched head to the secondary map, whether the original primary
operation is installed or removed. Only the binding interprets its opcode.
