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
export SYLC="$SDK/bin/sylc" SYLC_C="$SDK/bin/sylc-c"
export ASSEMBLY="$SDK/bin/syl-assembly" SYL_ASSEMBLY="$SDK/bin/syl-assembly"
```

Use absolute paths. Create a project with a writable profile, bindings and
extensions, and links to the installed core, DMA and packages. Each example
below uses its own project. Start with a directory that does not exist.

```sh
python3 "$SDK/install.py" init B "$PROJECT"
cd "$PROJECT"
export CPU_LAB="$PWD" SYL_LSP="$SDK/bin/syl_lsp-base"
syl-assembly build profiles/b/v0.profile build/v0
syl-assembly verify profiles/b/v0.profile build/v0
syl-assembly explain profiles/b/v0.profile rv.ADD4
```

For B editing, see `profiles/b/README.md`. The Vim commands are in
`tools/assembly/assembly.vim`. Follow the checked rename with a rebuild.

```sh
python3 "$SDK/install.py" init C "$OTHER"
cd "$OTHER"
export CPU_LAB="$PWD" SYLC="$SYLC_C" SYL_LSP="$SDK/bin/syl_lsp"
python3 -IB profiles/c/install.py --profile P0 --lab . --out build/p0
python3 -IB profiles/c/install.py --profile P0 --lab . --out build/again \
    --verify build/p0/assembly.json
```

For C, edit original Syl declarations under `profiles/c/bindings` and
reinstall. Follow `profiles/c/README.md` for parameter changes. Use
`syl_lsp` for definitions, references and rename. For A, follow the
quick start in `manual/README.md`. Use the comparison archive for A.

## Create an archive

From the repository root, with the compiler and assembly tool built from
the intended revisions, run the following. Cache the dependencies before
disconnecting if building from source. The packer and installer never run
Cargo, download dependencies or regenerate source locks.

```sh
cargo build --offline --locked --release -p sylc -p syl_lsp
cargo install --locked --offline --path cpu-lab/tools/assembly --root "$TOOLS"
python3 cpu-lab/tools/distribution/install.py pack --lab cpu-lab \
    --sylc "$MAIN" --sylc-c "$NATIVE" --assembly "$TOOLS/bin/syl-assembly" \
    --base-lsp "$MAIN_LSP" --lsp "$NATIVE_LSP" --validation --out sdk.tar.gz
```

`MAIN` and `MAIN_LSP` are built at 0296e999. `NATIVE` and `NATIVE_LSP`
include the native assembly changes. Keep separate Cargo target directories
for different revisions. Record the commit, compiler versions and SHA-256
output separately from the archive. Tar entries use sorted paths, fixed
permissions and zero timestamps. Executable contents and compressed bytes
can depend on toolchain versions.

For a single production route use `pack --only B` with just `--sylc`,
`--assembly` and optionally `--base-lsp`, or `pack --only C` with
`--sylc-c` and optionally `--lsp`. Omit `--validation` for either.
Use `install --only B` or `install --only C` to require that exact archive.
The installer rejects projects for absent candidates. The assembly
debugger uses an external generator only when verifying a B profile.

* `--debug` adds the debugger and events package. It requires `tools/debug`.
  Both language servers work independently of this option.
* `--validation` adds the comparison matrix for use in `$SDK/cpu-lab`.
* `--system` adds the SRAM/UART interconnect, oracle and wired system replay.
  These tests require Icarus Verilog with vvp.
* `--products` adds the Parallax, RISC-V and privileged test trees. It
  needs all three product sources and their dependencies. In the initialized
  project edit `package/profile.toml` for Parallax, `bindings/` for the
  RISC-V front end and `extensions/policy.syl` for privileged policy.
  Consult each product's documentation for additional tools.

The installed directories have mode 0555, source files 0444. The owner can
make their own installation writable for cleanup. Run `verify` before and
after an experiment, and compare the lock digest with a trusted copy.

Export the nine candidate and host combinations with the matrix's actual
parameters and hashes using `python3 -IB freeze.py "$SDK"`. Each configuration
hash binds the candidate, host, explicit overrides, applicable compiler,
generator if applicable, and a hash of all shared sources and that candidate's
profile directory. The separate SDK lock covers test drivers, metadata,
editor tools and documentation. Record seeds with the run reports.
