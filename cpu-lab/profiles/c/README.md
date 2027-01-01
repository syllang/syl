# Native downstream projects

Install the compiler and language server from a checkout containing native
assembly support. Run from the repository root with the locked crates cached.
Use absolute executable paths because the tests start tools inside each project.

```sh
cargo build --offline --locked -p sylc -p syl_lsp
export SYLC="$(realpath "${CARGO_TARGET_DIR:-target}/debug/sylc")"
export SYL_LSP="$(realpath "${CARGO_TARGET_DIR:-target}/debug/syl_lsp")"
work=$(mktemp -d)
python3 -IB cpu-lab/profiles/c/install.py --profile V0 --param LATENCY=3 --out "$work/core"
python3 -IB cpu-lab/profiles/c/install.py --profile V0 --param LATENCY=3 \
  --out "$work/replay" --verify "$work/core/assembly.json"
```

Each output directory must be new. The installer copies ordinary Syl sources
and writes a project manifest. The compiler resolves local packages offline,
freezes endpoints, runs DRC, selects a concrete Instance v1 and emits SystemVerilog.
The installer only packages the results. The local package version is 1.0.0
and the actual contents are pinned by SHA-256 in `syl.lock`.

| Profile | Editable install | Selected source and top | Example parameters |
|---|---|---|---|
| V0 | src/bindings/v0.syl | src/cores/inorder/v0.syl, V0 | LATENCY=3 RF=1 ADD1=false |
| P0 | src/bindings/p0.syl | src/cores/ooo/p0.syl, P0 | LATENCY=3 ADD1=false |
| V11 | src/bindings/v0.syl | src/cores/inorder/v11.syl, V11 | DUAL=true ADD0=false RF=1 |
| P | src/bindings/extra.syl | src/system/p.syl, PInstalled | GEN_BITS=1 SQ=2 CFU0=false |
| D | src/bindings/d.syl | src/bindings/d.syl, DmaTop | N=3 RR=false L=3 |

Pass each override separately with `--param`. Hosts and dependencies are
read-only copies. Open the output directory in the editor. After an edit,
run a fresh concrete check, e.g. from the V0 project directory run
`"$SYLC" check src/cores/inorder/v0.syl --top V0 --param LATENCY=3`.
Supply the edited file with `--binding path/to/v0.syl` to install a new
project and freeze a new record. Retain a pristine project for replay.
The parameter `LATENCY` reaches the shared multiplier through the parent
cell. The two operand services each admit two consumers. Reduce the
declared capacity to one to see the conflicting requests. See
[endpoint semantics](ENDPOINTS.md) for directions and priority.

## Keeping an editor change

For example, in a distribution containing the installed tools and the
`cpu-lab` tree, use the following workflow from its root. Point `SYLC`
and `SYL_LSP` at the supplied executables.

```sh
work=$(mktemp -d)
installer=cpu-lab/profiles/c/install.py
python3 -IB "$installer" --profile D --out "$work/dma"
# Open $work/dma and rename fabric to copy_engine in src/bindings/d.syl.
binding="$work/dma/src/bindings/d.syl"
python3 -IB "$installer" --profile D --binding "$binding" --out "$work/edited"
python3 -IB "$installer" --profile D --binding "$binding" --out "$work/replay" \
  --verify "$work/edited/assembly.json"
```

Keep editing the file named by `--binding`. Its contents enter each new
installation. Compiler errors during installation point back to that file
and to the original dependency sources. The edited directory's old record
will fail verification. Open the new project to inspect the new instance.

## Additional modules in an installed SDK

After unpacking the SDK, set `sdk` to its absolute installation path. Create
an editable project with `python3 "$sdk/install.py" init C "$work/app"`.
From that project, use `SYLC="$sdk/bin/sylc-c"` and
`SYL_LSP="$sdk/bin/syl_lsp"`. For a new module `extensions/example.syl`,
import its declaration with e.g. `use extensions.example.logic32` in
`profiles/c/bindings/v0.syl` and call it on the appropriate lane.

```sh
cd "$work/app"
export SYLC="$sdk/bin/sylc-c" SYL_LSP="$sdk/bin/syl_lsp"
python3 -IB profiles/c/install.py --profile V0 --dependency extensions/example.syl --out "$work/custom"
python3 -IB profiles/c/install.py --profile V0 --dependency extensions/example.syl \
  --verify "$work/custom/assembly.json" --out "$work/custom-replay"
```

Repeat `--dependency` for each additional Syl file, including imports used
by a new module. The path is relative to the project root selected by
`--lab`. Only listed files enter the lock. A new first path segment creates
a new package. Replay checks the same declarations against the saved lock.

## Reading the record

`assembly.json` contains a distinct `syl.nativeAssembly` schema version,
the original instance, local package identities, source and tool digests,
hierarchy, evaluated parameters and source ranges. Join an instance's
canonical module path with its package, hierarchy path and parameters.
Within that scope each binding names its service, chosen endpoints, rank,
capacity and rejected alternatives. Source spans are locations, not keys.
`source-map.json` maps generated names to source ranges. Its digest uses
project-relative paths so a fresh build in another directory can match.
Replay checks the original inputs and artifacts, reuses the lock without
refreshing it, builds a new project and compares the records. Keep the
same compiler binary, installer, overrides and dependency source contents.
A digest mismatch requires a new installation. These local checks detect
stale records. They do not authenticate a third party.

## Reproduction

With Python 3.11+, Icarus Verilog and vvp on PATH run

```sh
python3 -IB cpu-lab/tests/native/install_test.py --out "$work/products"
cargo test --offline --locked -p syl_query assembly_endpoints
```

The suite drives the installed instances, checks their emitted RTL with
the same pre-edge and post-edge samples and uses the public matrix models.
It also exercises three relocated builds, stale artifacts and an LSP session
against a real DMA project. For a single profile add `--profile D`, `--profile
V0` or `--profile P0`. Outputs retain stimuli, traces and event comparisons.
Default seed is 20261230. This smoke test covers a small public program on
each host. Independent mutations and author trials are separate checks.

## Production SDK

For the C-only system and product archive, see the [V11, P, P2, V1 and V2
instructions](system/README.md). The system installer supports V11 and P.
The product-specific entry points for P2, V1 and V2 take different kinds
of downstream Syl source.
