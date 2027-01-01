# W2 assembly decision

**The production SDK ships C, the native assembly route.** A remains the
hand-wired behavioral control. The archived B implementation generated a
Syl top from a package list. Recover that generator and the three-way
performance tools from the frozen Git revision below.

Both candidates passed the independent oracle, required mutations and
paired downstream exercises. The comparison covered V0, P0 and DMA, 120
permutations, six restores, 159 negative controls and 33 RTL faults.
The domain review checked deletion without damaging the other installation.
The interface review reproduced the extra generation required for a Vim
jump after a failed B build. C supplies native locations, refreshes the
installation lock and derives DMA channel numbering. The protocol review
checked local reset under backpressure and command ownership. C met the
absolute feedback and memory budgets and removed reproducible manual
steps. That resolves the selection before the maintenance tie-break.

The original SDK exceeded 500 ms on body edits. After applying the same
six shared fixes to both release bases, C body p95 was 230.250 ms on the
original input and 219.822 / 217.976 ms in two clean-workspace runs. Both
release bases passed MVP, with worst HWIR and emit p50/p95 of 17.830/29.022
ms across the rounds and four-snapshot memory at most 29,960 KiB.
The corrected paired UX results use the original V-B and independently
realigned V-A and V-C trials. Median V-C repair took 13.413 s with C and
8.013 s with B. C still requires explicit host protocol wiring.

The 15% rule requires repetition and attribution. The initial patched
batch retained a failed V0-sync A process exit. Two subsequent full runs
completed all 126 trials each. With matching physical results reused,
the full validation process remained slower for C than A. Relative p50
changes in the first two valid sets for each case were +26.62/+27.10%
for V0-base, +26.49/+28.54% for V0-sync, +19.13/+20.19% for D-base and
+21.67/+19.69% for D-fixed. The compiler timing ends before the native
`inspect --json` call. Remaining time also includes evidence checks.
The original routed P0-sync process grew by 12.70/15.92% over A, with
higher routing cost. P0-base C missed 25 MHz by 0.096 ns on ECP5.
Keep these limits when interpreting the selection.

## Replaying the public assembly comparison

The comparison has three inputs. A is the hand-wired reference. B uses an
offline generator. C uses the compiler's native bindings. Use the W2 freeze
for experiments involving both candidates, even after one has been removed
from the release. The independent oracle and A remain available in source.

## Freeze and reconstruct

Run at the repository root with Git and Python 3.12+. Use a fresh output
directory for each invocation. Supply the full public commit IDs recorded by
the experiment owner. `BASE` is the compiler used for A/B. `FREEZE` contains
C's compiler and the complete public lab at the point of comparison.

```sh
BASE=0296e999fab1fe3707815d49e243b5d4b457bf2b
FREEZE=8376606425fc16d2850df599feeeec4794d2df02
tool="$PWD/cpu-lab/tools/choice/snapshot.py"
work=$(mktemp -d)
python3 -IB "$tool" pack --base "$BASE" --freeze "$FREEZE" --out "$work/archive"
```

Preserve both tar files and `sources.json` together, outside the SDK. Record
the printed SHA-256 of the manifest alongside the independent assessment.
Use that digest as `LOCK` when restoring. Restore checks both archives before
extracting any files. It needs no Git repository, worktree or branch names.

```sh
python3 -IB "$tool" restore --source "$work/archive" --sha256 "$LOCK" --out "$work/src"
```

With the recorded Rust toolchain, locked dependencies in the local Cargo
cache and Icarus Verilog on PATH, rebuild and exercise all three routes.
Build outputs go outside the restored trees. Use the original compiler flags
from the cost report for timed runs.

```sh
(cd "$work/src/base" && cargo build -j2 --locked --offline --release -p sylc \
  --target-dir "$work/ab")
cd "$work/src/freeze"
cargo build -j2 --locked --offline --release -p sylc -p syl_lsp --target-dir "$work/native"
cargo install -j2 --locked --offline --path cpu-lab/tools/assembly --root "$work/gen"
export SYLC="$work/ab/release/sylc" SYLC_C="$work/native/release/sylc"
export ASSEMBLY="$work/gen/bin/syl-assembly"
python3 -IB cpu-lab/tools/matrix/run.py --out "$work/matrix" --seed 20261230 \
  --mutate --permutations 20
python3 -IB cpu-lab/tests/matrix/matrix_test.py "$work/matrix" --index "$work/index.json"
python3 -IB cpu-lab/tests/matrix/rtl_mutation_test.py "$work/matrix" --out "$work/rtl"
```

This reconstructs the public tests. Separate reviews cover blind extension
tasks, independently injected faults and the cost comparison. Never include
private assessment inputs in the source commit.

The historical SDK used mixed source revisions. The original native
compiler was built at `ab4d6d57284515c05cf07b34762333031b887a2d`.
The fixed compiler trees were `b3fb3033c1b4a96a08f3c90375a92a9b4ebcf68f`
and `a2975e3da201ff70c858c2776a4d385d357040a9`. For the exact release
measurements use the archived SDKs and their pinned input manifests.
Their SHA-256 values are
`eaf5c584b6e3dcc3611b409ee8e63b0074d14eda452907be058c6d32b1bf9c44`
(original) and
`1c29b8dd5da78b0e605c47c091c84acb63138bfb4137ffc11f2cb62926e02452`
(fixed). The public source replay above uses the integrated compiler.

## Release checks

Before promotion, review each candidate's mandatory mutations, replay,
synthesis, installation, duplicate facts, downstream edits and diagnostic
locations. Retain the independent domain, interface and protocol reports
with their counterexamples. If neither qualifies, preserve the failing
inputs, repair and repeat the independent assessment. A remains a reference
throughout. C must work for CPU and DMA within budget and remove a demonstrated
failure or manual step of B to win on that basis. For equivalent candidates
prefer the smaller maintenance surface, with ties going to B.

Once selected, check a clean export of the production **source** tree.
The audit looks for the known candidate roots, compiler interfaces,
reference wiring and model. It cannot establish runtime independence by
itself. Separately build, install and exercise the selected SDK with the
other compiler or generator absent. Verify the lock and reject initialization
of the archived route.

```sh
python3 -IB "$tool" audit --selected C --root "$RELEASE_TREE"
```
