# Replaying the public assembly comparison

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
python3 -IB "$tool" audit --selected "$WINNER" --root "$RELEASE_TREE"
```
