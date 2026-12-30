# From the first retirement difference to RTL

Run from the repository root with Python 3.10+ and a matching compiler
and language server. The debug tools prefer `sylc-c` on PATH and fall back
to a local `sylc`. Set `SYLC` to override the compiler. The tests accept
`SYL_LSP` for the server. All examples use the adjacent `cpu-lab/events` package.

For an installed native SDK, set `SYLC=$SDK/bin/sylc-c`,
`SYL_LSP=$SDK/bin/syl_lsp` and `CPU_LAB=$SDK/cpu-lab` in the environment.
For direct replay pass `--lsp "$SYL_LSP"`.

## Reproduce

```sh
cargo build --locked -p sylc -p syl_lsp
export PATH="$PWD/target/debug:$PATH"
python3 -IB cpu-lab/tests/debug/debug_test.py
python3 -IB cpu-lab/tests/debug/cores_test.py
```

The first test simulates a counter with two retirements at the same PC,
checks the second token and exercises absent probes, stale source, image,
lock, map and RTL, and changes to the replay prefix. The second test
injects a multiplier defect into isolated copies of V0 and P0, compares
simulation to the independent ISA oracle, and checks the execution grant,
writeback and commit. It checks offer and request spans, capacity and
priority and rejects a renamed installation. Both tests compare the
focused CLI and stdio LSP reports.
Set `CPU_LAB` to use another staged tree for the hardware and profiles.
With the W3 system sources installed, run the same checks on V11 and P.

```sh
python3 -IB cpu-lab/tests/debug/cores_test.py --products
```

This case uses V11's `V11Units_0.units.multiply.rsp_value` and P's
`P0Execute_0.multiply.rsp_value` and rejects an unrelated package, a
different placement and a forged manual reason. The fixture copies
the standalone import closure to exercise editor verification. It
injects a fault before compilation in that private copy. It does not
exercise the SDK installer or a memory transaction.

## Capture

```sh
python3 -IB cpu-lab/tools/debug capture --root src --source src/top.syl \
  --top Top --bindings probes.json --pin packages.lock --out build
```

The package root must contain the source. Pass `--param NAME=VALUE` per
override and repeat `--pin FILE` for every external contribution or generator
input. The compiler pins sources and manifest dependencies in instance v1.
Use `--resource DECLARED=PATH` relative to the root for standalone images.
Unpinned images are rejected. The output must be a new directory. Its
read-only files include a strict v1 instance, combined RTL, source map
and the independent `syl.debug.build/1` envelope.

For an explicit connection (manual control A) use a probe file like this one.

```json
{"package":"arithmetic@1","probes":[
  {"slot":0,"stage":"execute","signal":"mul.rsp_value",
   "install":"mul","reason":"lane 0 has the sole multiply port"}
]}
```

An explicit reason is valid only when the immediate parent has no frozen
services. Native probes use the source namespace as the package name,
for example `mul@1` for `packages.mul.killable_mul_lo.KillableMulLo`.
The name is checked against the declaration. Version identity relies on the
pinned contribution manifest and its trusted dependency inputs.

For a native named placement (production C) omit `reason`. Capture and replay require
the named instance in the hierarchy and reads its incoming service
requests and selected offers from the parent. Both variants accept
a pair of integer `mask` and `value` fields for instruction matching.

## Replay

Run the design with the saved instance. Put the returned `debug_build`
in both event headers' `config` and the returned `design` in the DUT
header. Use distinct physical tokens across harts and generations. Record
the pre-edge slot and token at each relevant transfer. Keep the SHA-256
digest returned by `seal` separately at comparison time.

```sh
python3 -IB cpu-lab/events compare ref.jsonl dut.jsonl --prefix failure
python3 -IB cpu-lab/tools/debug seal --failure failure
python3 -IB cpu-lab/tools/debug explain --root src --source src/top.syl \
  --bindings probes.json --pin packages.lock --out build \
  --failure failure --evidence "$EVIDENCE" --lsp syl_lsp
```

Repeat all resource and pin arguments used for capture. Explanation
verifies current inputs before replaying the comparison. For a DIFF it
joins hart and order to the DUT token, follows the recorded timeline and
selects a unique probe by slot, stage and optional decode. Each hit gives the
canonical installation key, drivers, source and generated ranges. UTF-16
positions and byte offsets are zero-based and half-open. Missing probes
produce an explicit missing layer. A non-architectural failure cannot be
located by retirement and exits with a diagnostic.

The optional editor check requires a standalone source set without memory
images. It sends the strict instance object to `syl/inspect` and rejects
disagreement with `sylc inspect --focus`. CLI inspection also supports
pinned images. Old v1 instances remain readable via `sylc inspect --instance`.
They need a fresh capture before a dynamic trace can be associated with them.

A digest detects edits relative to trusted capture and comparison. It
cannot authenticate a fabricated trace, prove the original simulation
ran, or recover missing observations. A hit identifies the instrumented
signal and its drivers. Confirm causality in the design. The debug envelope
uses local absolute paths and must be regenerated after moving a build.
