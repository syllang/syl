# Rising-edge observations v1

Run from the repository root with Python 3.10+ and the standard library.
The RTL exercise additionally uses the existing RV32 prerequisites (Clang with
RV32 target, LLD, Verilator and C++17, plus Cargo or a built compiler via
`SYLC`). Supply new output paths.

```sh
python3 -IB cpu-lab/tests/events/compare_test.py -v
python3 -IB cpu-lab/tests/events/rv32_events_test.py --out /tmp/rv32-events
python3 -IB cpu-lab/events compare /tmp/rv32-events/isa.jsonl /tmp/rv32-events/rtl.jsonl \
    --require-bus --prefix /tmp/rv32-events/unexpected
python3 -IB cpu-lab/events replay /tmp/rv32-events/flip
```

The first suite exercises repeated PCs, slot reuse, dual retirement, two harts,
late physical writes, bad observations, tail checks and failure replay. The
second compiles Rv32Core and runs the RV32IM pipeline program with seeded
backpressure. The independent ISA machine runs to its own terminal trap.
The Verilator bridge records settled bus controls before each rising edge,
registered retirement and pins after it, and each input including don't-care
data. A fresh instance replays the pins from JSONL. The existing native
four-state runner also checks its split pre-edge and pulse stimulus. A flipped
writeback in the observation stream is replayed separately, preserving raw pins.

Rv32Core has no next-PC or internal dynamic identity port. Its adapter infers
next PC from the next observed retirement, holds PC for a terminal trap, and
numbers WB events in arrival order. A prefix can reproduce an event difference
offline but a next-PC discrepancy would need the subsequent WB sample to
verify that inference from pins. This exercise covers the terminal-trap example
only. Distinct accept/execute/cancel tokens require a host exporting those taps.

## Adapter contract

Put `cpu-lab` on `sys.path` and import `events`. Constructors in
`events/__init__.py` return JSON objects. Use `events.write(path, header, frames)`
with an iterable of per-edge frames. It creates a UTF-8 JSONL file exclusively.

* The first object has schema `syl.cpu.events/1`, sampling
  `posedge:pre-handshake,post-state`, string design, model, tool and image
  identifiers, unsigned seed and object config. Use an image digest and put
  shared architectural settings in config. Image, seed and config must agree.
* Record every edge starting at cycle zero, including stalls. Put all
  nondeterministic choices in inputs. Capture transfers with settled pre-edge
  valid and ready (use `fire` to reject unknown controls). Record post-edge
  observations in state. Inputs/state are opaque replay data. Adapters must
  reject unknown active values before numeric conversion. The checker rejects
  noninteger architectural values. Never count a held valid repeatedly.
* Each arch entry is one retirement or trap occurring on the edge. Use either
  pre-edge retiring payloads or registered reports of that edge, never both.
  Emit oldest first. Each hart's order starts at zero and increments by one.
  Tokens are trace-wide unique strings including hart and generation.
  `(hart, order)` links the entry to its token. No architectural sorting
  or deduplication occurs. GPR is null or a register/value pair, CSR a list
  of address/value pairs. A nonempty trap object excludes GPR and store.
  Numeric fields are unsigned. Compare identical ISA encodings and conventions.
* Debug entries carry slot, token, stage and optional parent, reason and
  transaction strings. Cycle is inherited from the frame. Emit accept,
  execute, cancel, memory and commit observations in tap order. Accepted
  tokens must retire or cancel by drain. Cancelled tokens cannot retire.
  When supplied, commit taps must list exactly that edge's architectural
  tokens in order. The checker does not infer scheduling or decode instructions.
* A store on an arch entry has byte_addr, mask, data and a per-hart unique
  logical_store_id string. Use bus only for completed physical departures,
  with hart and the same payload, at or after retirement. For split writes
  record beats in debug and emit one reassembled departure. The checker
  matches by hart and ID, even across cycles. Supply `--require-bus` to
  detect loss of **all** departures on the DUT. Once any departure appears,
  that side must drain every store. Reference and DUT tokens and local IDs
  may differ. Bus timing and debug schedules need not match.
* A nonempty wait reason identifies a genuine external block declared by
  the harness. It spends a separate budget. Internal stalls spend the first
  or idle budget (before or after first retirement across the stream).
  These budgets count empty edges between architectural events including
  drain, reset on progress, and fail when exceeded. Defaults are 1000 first,
  1000 idle and 10000 external edges. The producer must also bound capture
  to return a finite file even for a stalled device.
* Both streams must end with exactly one `{"end":N,"drained":true}` after
  N frames, no trailing data, no unmatched retirement and no outstanding
  tracked transaction. A pair with no architectural events fails.

## First difference

`compare` exits 0 for a match, 1 for a trace failure, 2 for usage or I/O
errors. Python callers use `events.compare(ref, dut, prefix=new_directory)`.
Failure reports give both cycle cursors and consumed line counts, footer
status, and the first unmatched item or violated invariant. The comparator
advances the ISA lazily by hart, buffering other harts. It stops at the
first failing check and copies only the consumed prefix of each file plus
thresholds and report in `failure.json`. The indivisible replay unit is a
whole edge, including both slots. No artificial footer is appended.
`replay` returns success only on reproducing the saved failure exactly.
It reruns the comparator on recorded observations. Re-executing hardware
also requires the original design and an adapter such as `replay_pins`.

| Mutation | First failure |
| --- | --- |
| Flip a register value | DIFF on gpr |
| Omit a retirement | ORDER or MISSING |
| Duplicate a logical or physical store | DUP_STORE or DUP_BUS |
| Swap same-edge slots with their orders | ORDER |
| Finish either stream early | EXTRA, MISSING or TRUNCATED |
| Exceed progress budget | FIRST_TIMEOUT, IDLE_TIMEOUT or EXTERNAL_TIMEOUT |
