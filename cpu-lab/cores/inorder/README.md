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
