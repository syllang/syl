# From the first retirement difference to RTL

Run from the repository root with Python 3.10+, `sylc` and optionally the
matching `syl_lsp` and `syl-assembly` on PATH. Set `SYLC`, `SYL_LSP`
(for tests) and `SYL_ASSEMBLY` to absolute executable paths to override
these defaults. All examples use the adjacent `cpu-lab/events` package.

## Reproduce

```sh
cargo build --locked -p sylc -p syl_lsp
cargo install --locked --path cpu-lab/tools/assembly --root target/debug-tools
export PATH="$PWD/target/debug:$PWD/target/debug-tools/bin:$PATH"
python3 -IB cpu-lab/tests/debug/debug_test.py
python3 -IB cpu-lab/tests/debug/cores_test.py
python3 -IB cpu-lab/tests/debug/cores_test.py --native
```

The first test simulates a counter with two retirements at the same PC,
checks the second token and exercises absent probes, stale source, image,
lock, map and RTL, and changes to the replay prefix. The last two commands
inject a real multiplier defect in isolated copies of V0 and P0, compare
native simulation to the independent ISA oracle, and check the execution
grant, writeback and commit. Both paths compare the full focused inspection
to a running stdio language server. The B path verifies installation and
service origins. The native path checks parent offer and request spans,
capacity and priority. Each test also rejects a renamed installation.
Set `CPU_LAB` to use another staged tree for the hardware and profiles.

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

For an explicit connection use a probe file like this one.

```json
{"package":"arithmetic@1","probes":[
  {"slot":0,"stage":"execute","signal":"mul.rsp_value",
   "install":"mul","reason":"lane 0 has the sole multiply port"}
]}
```

For a native named placement omit `reason`. The tool then requires
the named instance in the hierarchy and reads its incoming service
requests and selected offers from the parent. Both variants accept
a pair of integer `mask` and `value` fields for instruction matching.

For a B installation add `--profile profiles/b/v0.profile` and set
`--root` to the installation's `src` directory, `--source` to its
`top.syl`, and `--top Bv0`. A probe file for that profile looks like this.

```json
{"probes":[{"slot":0,"stage":"execute","endpoint":"pipe",
            "signal":"V0_0.V0Units_0.KillableMulLo_0.rsp_value"}]}
```

For B, the debug instance covers the entire generated `src` directory,
including reserved decoders used during installation. Pass that directory
as the simulation input, with `--package-root` pointing to the same
directory and `--instance` naming the debug instance. Keep `--source`
pointing to `top.syl` for the editor. This keeps the CLI and editor source
sets identical even if the top omits an import.

The installer verifies its own build, lock and generator. The plan
provides the decode, package version, circuit, schedule, chosen and
rejected providers. Origin positions are relative to the profile
directory. Edit the original declarations and regenerate after a rename.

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

Repeat all profile, resource and pin arguments used for capture. Explanation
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
