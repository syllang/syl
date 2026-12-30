# Candidate B · downstream static assembly

The Rust tool reads an explicit set of data files. It emits ordinary Syl and
uses an installed compiler for checking, concrete instance selection and SV.
No extension can run Rust, a command or a callback during collection.

## Install and reproduce

From `cpu-lab`, with Rust 1.88 or later and the locked crates in the local
Cargo cache, use a fresh prefix. Set `SYLC` to an absolute path if the compiler
is outside PATH. Python 3, Vim with JSON support, Icarus and vvp run the tests.

```sh
prefix=$(mktemp -d)
cargo install --locked --offline --path tools/assembly --root "$prefix" -j2
export PATH="$prefix/bin:$PATH"
export CPU_LAB="$PWD" SYLC="$(command -v sylc)"
profile=profiles/b/v0.profile
out="$prefix/v0"
syl-assembly build "$profile" "$out"
syl-assembly verify "$profile" "$out"
syl-assembly explain "$profile" rv.ADD4
python3 -IB tests/assembly/assembly_test.py
python3 -IB tests/assembly/decoder_test.py
python3 -IB tools/matrix/run.py --candidate B --permutations 20 --out "$prefix/matrix"
```

Use `p0.profile` and `dma.profile` with fresh output directories to build
`Bp0` and `Bdma`. The V0 top is `Bv0`. Run the simulator in the output directory.

```sh
sylc sim --interactive --package-root src --instance instance.json src/top.syl
```

Supply each simulation step on stdin as JSON. The regression script shows
native four-state and SV examples. The matrix uses independent public stimuli
and compares native and SV behavior for real CPU retirements and DMA traffic.

For an external project use the SDK's B initialization or create an editable
`profiles/b` alongside the ordinary package roots `cores`, `dma`, `packages`
and `extensions`. The project can reference read-only core sources.
`CPU_LAB` defaults to the directory two levels above the selected profile's
parent. Point it at the downstream root for editable extensions. No generated
source needs to be installed manually.

## Declarations and policy

Read `profiles/b/v0.profile` and `profiles/b/rv.pkg` together. Each declaration
takes one line. Whitespace separates fields, and # starts a comment.
Order is immaterial. The profile contains these records.

* `host V0`, `host P0` or `host Dma` selects the only allowed interface family.
* `use NAME VERSION` requires `NAME.pkg` in the profile directory, declaring
  exactly `package NAME VERSION`. Version strings must match exactly.
* `install ID OP UNIT SITE` names a distinct installation. OP and UNIT are
  qualified identifiers. Each declared operation must have an installation.
* `offer ID ROLE CAPACITY DELAY SHARING PRIORITY [DOMAIN]` describes a host
  service. A smaller priority number wins among compatible providers.
  Ties fail. The only directly consumable domain is `sync`. Requests crossing
  domains need a separately designed bridge. `after WRITE READ` documents
  the phase dependency. Cycles and other dependencies fail.
* V0 uses four RF reads, P0 two, and both have one queued write service.
  A read service is `exclusive` per lane and operand index with delay 0 or 1.
  Within a lane, disjoint operations share reads. A write service is `queue`
  with zero additional delay. The CPU's holding slots absorb contention.
* DMA derives N from the dense set of `channel0` through `channelN-1` sites.
  Its `memory` service has one request port, `round` or `fixed` arbitration
  and a minimum read response delay of 1 through 255. A uniform fabric
  implements up to 255 client installations. Each owns an outstanding ID.

Package records have the following forms.

* `source extensions/example.syl` declares each physical Syl input, relative
  to the project root. Include imported project modules explicitly.
* `op example.XOR fe00707f 0000300b 2 gpr` gives the mask and value in hex,
  operand count, and effect. The CPU contract is two UInt<32> operands
  and a GPR result. Use `command` for a permission-gated stateful operation.
  A memory client uses zero operands and the `memory` effect.
* `unit example.logic map extensions.example.logic32 0 wait` specifies a
  protocol, qualified public Syl declaration, advancing pipeline depth
  and holding capability. `map` uses `early0` or `early1`, `pipe` uses `pipe`
  with depth 1, 3 or 6, `freeze` uses `iter`, `commit` uses `cmd0` or `cmd1`,
  and `client` uses a DMA channel. Depth zero for a nonpipeline unit
  has no implication about runtime completion. The adapter's `wait` contract
  includes host holding slots. A rigid `fixed` producer cannot bind a queued
  service. The implementation must obey the published hardware port contract.

For example, put the following ordinary implementation in
`extensions/example.syl`.

```syl
map logic32(a: UInt<32>, b: UInt<32>) -> UInt<32> = a xor b
```

Add a sibling `example.pkg` under `profiles/b`.

```text
package example 1
source extensions/example.syl
op example.XOR fe00707f 0000300b 2 gpr
unit example.logic map extensions.example.logic32 0 wait
```

Add `use example 1` and `install leftXor example.XOR example.logic early0`
to the V0 profile. Multiple disjoint map operations can share one lane.
After reviewing any package or source modification, run
`syl-assembly lock "$profile"` and build. Update each affected profile lock.
Profile-only edits need no lock refresh. For the common multiplier experiment
change the depth once in `mul.pkg` and refresh both CPU locks.

## Editing, replay and limitations

* `build` requires a matching package lock. `generate` is the unlocked
  exploratory path for matrix variants. It only resolves bindings and
  emits source, without compiler checking. Always use `build` for acceptance.
* `plan.json` contains normalized endpoints, rejected candidates and
  timing. `origins.json` associates generated lines with declaration and
  reference spans. `build.json` binds file hashes, tool and signature hashes,
  the package lock, the compiler binary, unmodified Instance v1 and
  `rtl.json` from Syl's SV source mapper. `verify` checks current inputs,
  regenerated sources, saved artifact digests and instance compatibility.
  Rebuild when moving a project because compiler source URIs are absolute.
* A signature hit reuses resolution across source body edits. Changing any
  emitted Syl input rebuilds the compiler artifacts for that root. Moving
  declaration lines alone refreshes the index and rechecks the instance.
  Different profiles need separate output directories.
* `complete PROFILE PREFIX` lists symbols. `definition PROFILE OUT FILE LINE`
  returns original declarations for an output-relative path such as
  `src/bindings/v0.syl`. `rename PROFILE OUT OLD NEW` edits tokens in the
  active profile and its package definitions, rebuilds and refreshes its
  lock. Rename within a namespace only. Renaming inside packages imported
  by sibling profiles is refused before any file is written. Files outside the manifest
  closure and Syl source names are outside this rename's scope.
* In Vim set `g:assembly_profile` and `g:assembly_out` to absolute paths,
  then source `tools/assembly/assembly.vim`. Commands include
  `:AssemblyDefinition rv.ADD4`, `:AssemblyExplain rv.ADD4`,
  `:AssemblyRename rv.ADD4 rv.SIMD` and `:AssemblyBuild`. Use Ctrl-X Ctrl-O
  for completion. Save buffers first. Generated files are read-only.
* This prototype supports the flat hardware interfaces in these three
  hosts. Arbitrary Syl signatures are unsupported. P0 has two admission sites sharing a
  single issue path. The binding generates p_extension from the ISA package.
  The checker rejects encodings overlapping the reserved p_base map. Dynamic tokens and retirement
  causality come from execution traces, never from the static installation ID.
