# W4 product DX

This directory prepares editable upstream starts and checks the four paired
environments. Calibration executes unmodified products. It gives no credit
for implementing, diagnosing or repairing a blind extension.

## Public replay

Run from a merged Syl checkout containing the bench, reference, CPU, test and
distribution directories. The tested host uses CPython 3.14, GraalVM CE
17.0.8, sbt 1.10.0, Scala 2.12.18, Clang and LLD 22.1.8 with RISC-V
targets and Icarus 14.0 devel. Use Bash, Git and a writable local filesystem.
Prepare limi with [the reference instructions](../../reference/limi/README.md).
Its verified extracted tree must include the original Scala and RTL assets.
Use a fresh directory for every build. Upstream Scala tools can write to a
sibling parallax-soc directory. Keep the parent isolated.

Set LIMI to the extracted limi root, SDK to a verified installed CPU kit
built with the distribution tool's --products option and SYLC to the
production compiler under SDK/bin. Add SDK/bin to PATH. The single-platform
kit must have the same compiler and locked source inputs for all authors.
Optionally set VEXII_SOURCE as described in the
[VexiiRiscv build](../../reference/vexii/README.md).

```bash
set -euo pipefail
d=$(mktemp -d)
lab=$PWD/cpu-lab
u=$lab/bench/dx
python3 -IB "$lab/tests/dx/test_freeze.py"
"$lab/reference/vexii/generate.sh" "$d/reference"
"$u/export.sh" "$d/reference"
python3 -IB "$u/upstream.py" prepare --vexii "$d/reference/runtime.txt" --work "$d/vexii"
python3 -IB "$u/upstream.py" prepare --limi "$LIMI" --cache "$d/jars" --work "$d/limi"
for task in P2 V1 V2; do
    b="$d/vexii"
    if [[ $task == P2 ]]; then b="$d/limi"; fi
    python3 -IB "$u/upstream.py" build --profile "$task" --lock "$b/lock.json" \
        --src "$b/src" --out "$d/rtl/$task"
done
python3 -IB "$lab/tests/dx/test_pairs.py" --sdk "$SDK" --rtl "$d/rtl" --out "$d/calibration"
```

The Vexii classpath is exported once in the freshly generated project.
Retain the JARs at their resolved paths. The lock verifies every JAR on
each rebuild. The project HEAD and both submodule HEADs are checked at
preparation. Audit the fresh checkout and the recorded generation command
as part of provenance review. A JAR digest alone cannot establish origin.
The adjusted limi inputs use the shared regenerate.py compatibility edits
before measuring the first author change. No Scala compatibility adaptation
or third-party checkout is copied into this repository.

| Pair | Starts and observable calibration |
|---|---|
| P2 | limi edf477ab351a471cc0e5e1f3272b2551a2f4f9df, regenerated 32/16 queues, six-stage behavioral multiplier and zeroed ICache metadata. Syl Parallax at matching queue depths. Signed multiply and a dependent integer write retire in order. |
| V1 | VexiiRiscv ecbe1e1df2bf1a73fbdf2672d9efa640b84dca88 and Syl V1. Single issue RV32IMC, native uncached fetch, predictor on. Enable upstream BTB boot clear for four-state RTL simulation. Exercise split words, a backward loop and a taken redirect. |
| V2 | Same upstream and Syl SystemCore. Single issue RV64IMA, Sv39, PMP, no I/D caches. An S-mode load through a mapped alias succeeds. Invalidation after a PTE change produces a load page fault with the correct address. |
| PRIV | Separate program on the V2 start. Check CSR swap, set and clear, the old values, and a U-mode unauthorized write followed by a machine read. |

The same binary drives both RTL simulations in each row. Preserve image.bin,
the full trace.log files, generated RTL, negative.log and calibration.json.
The compared architectural prefix ends at a marker write. PC, destination
and written value must agree for every nontrapping instruction. Zero-register
writes carry no data. The independent per-task checks also reject corrupted
writeback. Programs expose traps via handler reads. Cycle counts, bus
protocols, speculative traffic and compressed instruction encodings can
differ. The Vexii cacheless test RAM is a 64 KiB window starting at
0x80000000. It rejects AMOs and applies deterministic command backpressure.
The Syl system bench injects retries. The P2 product bench uses seed 2026.
Omit --sdk only for engineering smoke tests. Those records cannot be frozen.

## Preparing the trial

Follow the [coordinator runbook](HANDOFF.md) before any reveal. Freeze
the paired semantic rejection contract outside the sealed question tree.
The examples below use its absolute path in CONTRACT and the independently
recorded freeze digest in SEALED_SHA256.

The analyst keeps the prompts, injected changes, oracle, command logs,
calibration and original editable source snapshots outside all author roots.
Freeze the production decision, commits, installed documentation and launch
environment before any reveal. Prepare three clean Git repositories from the
limi src, Vexii src and SDK init outputs. Keep upstream stock documentation,
Scala sources and frozen classpaths available read-only. Commit the adapted
starting trees locally, recording their distinct original revisions and
package locks. Each trial uses a fresh detached worktree at the recorded
start. Share no history of earlier attempts or rejected variants with authors.

Use an isolated bundle containing P2, V1, V2 and PRIV. Each has prompt.md,
test.bin and fault.json. Include the actual test_oracle.py, fault injector and
program sources in this same bundle. The published freeze hashes the
entire bundle, each prompt, firmware and fault specification. It includes
the schedule, compiler and tool digests, platform starts and calibration
digest. The analyst checks SDK verification and the exact platform links
again before each trial. No private material belongs in a public SDK.

```bash
python3 -IB "$u/freeze.py" --authors "$FIRST" "$SECOND" --model "$MODEL" --analyst "$ANALYST" \
    --syl "$PROJECT" "$SDK/lock.json" --limi "$d/limi/src" "$d/limi/lock.json" \
    --vexii "$d/vexii/src" "$d/vexii/lock.json" --private "$BUNDLE" --contract "$CONTRACT" \
    --calibration "$d/calibration/calibration.json" --output "$d/freeze.json"
```

Use [the paired recorder](../README.md) with the exact platform names Syl,
limi and VexiiRiscv. Pass --upstream on the two Scala platforms. The two
authors must have no candidate or question development context. Assign only
the current prompt and platform, reusing identical prompt bytes on both
sides. Use a fresh context every time. Run with the same model, tool set
and CPU affinity, away from competing builds. Record installation, learning,
implementation through the first pass and diagnosis through verified repair.
Capture every attempt, access and manual step. Keep all builds outside the
worktree and preserve generation, compilation and retest time.

Before repair, seal implementation.diff, enter repair and apply the frozen
change to the author's actual extension. Verify exactly one changed failing
fault observation before allowing repair. A failed build unrelated to the
seeded defect is insufficient. Verify the corrected source against the same
black-box oracle and preserve final.diff. After repair run 21 warm feedback
commands on the corresponding built simulation. Each rechecks unchanged
sources and simulator inputs, runs the program and verifies the architectural
result. This metric covers repeat test feedback. Record full rebuilds in the
implementation and repair phases. Do not discard failed samples.

```bash
python3 -IB "$u/audit.py" --freeze "$d/freeze.json" --out "$d/report" --private "$BUNDLE" \
    --contract "$CONTRACT" --sha256 "$SEALED_SHA256" "$TRIALS"/*
```

Keep pairs.json restricted because it references author edits. summary.json
contains phase timestamps, feedback observations, measurements, counts and
digests without prompt, diagnostic or patch contents. Check that each
implementation and repair median is at most 1.25 times its upstream median.
Retain missing trials, failures, outliers and absolute results. Attribute
misses to capability, diagnostics, latency or documentation. Review diffs,
internal accesses, author isolation, provenance, order and the original
oracle commands independently. Existing Syl extension points require zero
shared core, decoder, hazard table or tool edits, one declaration per fact
and no scheduler-internal reads. Count native upstream edits separately.
A complete measurement still requires independent sign-off.
