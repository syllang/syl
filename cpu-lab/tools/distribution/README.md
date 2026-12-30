# CPU lab offline SDK

Use a new directory on a Unix filesystem. Installation uses Python 3.10+ and
the standard library. Supply executables built for the target machine. Check
the archive SHA-256 against the distributor's published value. The internal
lock detects changed contents and file modes. It cannot establish authorship
or guard against the file owner deliberately changing both files and lock.

## Install and use

```sh
python3 install.py install "$ARCHIVE" --sha256 "$EXPECTED" --prefix "$SDK"
python3 "$SDK/install.py" verify "$SDK"
export PATH="$SDK/bin:$PATH"
export SYLC="$SDK/bin/sylc-c" SYL_LSP="$SDK/bin/syl_lsp"
python3 "$SDK/install.py" init C "$PROJECT"
cd "$PROJECT"
export CPU_LAB="$PWD"
python3 -IB profiles/c/install.py --profile P0 --lab . --out build/p0
python3 -IB profiles/c/install.py --profile P0 --lab . --out build/again \
    --verify build/p0/assembly.json
```

This creates editable native bindings and extensions, with links to the
installed cores, DMA and packages. Only the native route is installed.
For C, edit original Syl declarations under `profiles/c/bindings` and
reinstall. Follow `profiles/c/README.md` for parameter changes. Use
`syl_lsp` for definitions, references and rename. The hand-wired reference and independent
oracle remain in the source repository. See the [selection record](../choice/README.md)
in the repository for historical comparison instructions.

## Direct compiler commands

When using the compiler directly in the editable project, pass **both**
package roots. The first exposes the linked core and package directories
along with local extensions. The second supplies the native bindings.
A binding root alone can leave imports from linked directories unresolved.
Use the executable under the SDK prefix, since its name is `sylc-c`.

```sh
cd "$PROJECT"
"$SDK/bin/sylc-c" check --package-root . --package-root profiles/c \
    cores/inorder/v0.syl --top V0 --param RF=1
# System SDK only
mkdir -p build
"$SDK/bin/sylc-c" instance --package-root . --package-root profiles/c \
    cores/inorder/v11.syl --top V11 --out build/v11.json
```

These commands leave the read-only links intact. For a verified, relocatable
package use the profile installer above. The direct top `P` is the core,
while profile P additionally exposes retirement classification on `PInstalled`.

## Create an archive

From the repository root, with the compiler and language server built from
the intended revisions, run the following. Cache the dependencies before
disconnecting if building from source. The packer and installer never run
Cargo, download dependencies or regenerate source locks.

```sh
cargo build --offline --locked --release -p sylc -p syl_lsp
bin="${CARGO_TARGET_DIR:-target}/release"
python3 -IB cpu-lab/tools/distribution/install.py pack --lab cpu-lab \
    --sylc-c "$bin/sylc" --lsp "$bin/syl_lsp" --validation --out sdk.tar.gz
```

Use the SHA-256 printed by the packer as `EXPECTED`. Both pack and install
accept `--only C` for existing callers. Other archive selections are rejected.
Record the commit and executable hashes alongside the archive.

* `--debug` adds the debugger and events package. It requires `tools/debug`.
  The language server works independently of this option.
* `--validation` adds the native validation matrix for use in `$SDK/cpu-lab`.
* `--system` adds the SRAM/UART interconnect, oracle and wired system replay.
  The board uses the verified native DMA binding with two channels,
  round-robin arbitration and latency three. The system gate exercises
  the V11 and P installations and rejects a missing DMA entry point.
  These tests require Icarus Verilog with vvp.
* `--products` adds the Parallax, RISC-V and privileged test trees. It
  needs all three product sources and their dependencies. In the initialized
  project edit `package/profile_test.toml` for Parallax, `bindings/` for the
  RISC-V front end and `extensions/policy.syl` for privileged policy.
  Consult each product's documentation for additional tools.

The installed directories have mode 0555, source files 0444. The owner can
make their own installation writable for cleanup. Run `verify` before and
after an experiment, and compare the lock digest with a trusted copy.

For a validation SDK, export the three host configurations with
`python3 -IB freeze.py "$SDK"`. Each digest binds the compiler, host,
explicit overrides, shared sources and native bindings. The separate SDK lock covers test drivers, metadata,
editor tools and documentation. Record seeds with the run reports.
