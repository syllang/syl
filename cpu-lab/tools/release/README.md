# Project regression evidence

Use a fresh, full Git checkout of the integrated revision. Run on Linux
with Python 3.11+ (3.14.7 for the pinned probe), the MSRV from Cargo.toml,
the pinned Rust toolchain with rustfmt and clippy, ripgrep, the hardware
tools in .github/workflows/hardware.yml, Node and npm, Java and sbt.
Install those tools first. See the repository workflows for CI versions.
The online packaging step and dependency resolution may populate caches.
The second package build requires cached dependencies and must produce
the same files. The installer checks the extracted offline distribution.

From the repository root, choose a new directory outside the checkout.
The full run builds into the checkout's target directory. It ignores
inherited SYLC, SYL_LSP, CPU_LAB and CARGO_TARGET_DIR overrides so it can
test the compiler in the selected revision.

```sh
evidence=$(mktemp -d)
export CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=2 CARGO_INCREMENTAL=0
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
python3 -IB cpu-lab/tools/release/gates.py run --out "$evidence/full"
python3 -IB cpu-lab/tools/release/gates.py verify --out "$evidence/full"
```

For a quick probe, both commands take repeated group selections.

```sh
python3 -IB cpu-lab/tools/release/gates.py run --group source --group preflight --out "$evidence/probe"
python3 -IB cpu-lab/tools/release/gates.py verify --group source --group preflight --out "$evidence/probe"
```

The default selection is source (each commit since the pinned baseline,
whitespace and evidence tests), preflight (pinned tools and boot ROM),
msrv, quality (including architecture, examples and public API),
hardware (seven groups), bindings (three SDKs, formal and cross-language
replay), and toolchain. Each selection checks for tracked changes.
A failure stops execution. Preserve the directory, address the failure
and start a fresh run. Packaging requires absent target/dist and
target/offline-dist directories.

Each step has a log and a row in results.json with the command, exit
code, elapsed seconds and log SHA-256. Archive results.json with the logs
and record its digest independently. Verification checks the same checkout
revision, step sequence, exit codes and hashes. It cannot authenticate an
untrusted manifest or qualify a different checkout revision. A partial
selection never verifies as a full run.

Project checks cover the repository's standard examples and SDKs. CPU lab
acceptance separately requires the selected production package, clean
downstream builds, extension changes, timed and physical measurements,
long regressions, product systems, board evidence and independent reviews.
The hardware group's FPGA flow does not program a board.
