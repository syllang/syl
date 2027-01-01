# Compatibility and clean-install gates

Run from the checkout, with fresh output directories. For the protocol
gate keep Git objects for main (0296e999) and verification/multiclock
(a6b011c5). The runner extracts only the SDKs and test fixtures. It uses
distinct Cargo outputs, including when the two SDK version strings agree.

```sh
python3 -IB cpu-lab/tests/compat/compat_test.py --main "$BASE" \
  --multiclock "$MULTI" --candidate "$NATIVE" --out "$NEW" --formal
```

Pre-cache the Rust and Scala dependencies. The gate needs Python 3.10+,
Cargo, Rust 1.88+, JDK 17, sbt, tar and Git. With `--formal` it also needs
the solver tools listed in `bindings/README.md`. Omit `--candidate` for
the two pinned baselines. The candidate is expected to have main's
clock interface. The Python SDK records pre-edge and post-edge samples
using the actual CPU multiplier. Rust and Scala verify both compatible
recordings against both simulators. All clients reject corrupted replies.
The dual-domain FIFO record uses schema v1 with additional scheduled
operations, which main must reject. The extended client checks the common
edge at tick 30 and earliest consumption at 86. A v1 instance produced by
main must still inspect correctly. A new unknown field and a stale source
digest must be rejected.

For the [offline SDK](../../tools/distribution/README.md) run

```sh
python3 -IB cpu-lab/tests/compat/distribution_test.py "$ARCHIVE" \
  --sha256 "$EXPECTED" --out "$DIST" --system
```

The SDK installs C only. The test starts
with an empty HOME and the SDK plus system tools in PATH. It verifies the
digest, creates external projects, builds all three hosts, removes and
restores one ADD4 installation on each CPU and rejects stale replay.
The optional system run checks four core configurations with ADD4 enabled
and disabled, including SRAM fault injection. It needs `iverilog` and
`vvp` installed under /usr/bin or /bin. Results include the command log,
output artifacts, exact package lock and a completion receipt. A receipt
does not cover timing, board operation or the independent usability trials.

## Production gate

From a clean native checkout, use the release compiler and language server
as absolute paths and a new output directory.

```sh
python3 -IB cpu-lab/tests/compat/production_test.py --only C --compiler "$NATIVE" \
  --lsp "$NATIVE_LSP" --out "$OUT"
```

The gate builds a system SDK with debug tools. It checks rejected routes,
missing or unexpected tools, modified cores, relocated V11 and P builds,
both register read modes, command recovery and the four system runs.
It checks the DMA source in the lock, installed instance, BoardIo instance
and each system result. Removing DmaTop from a private copy must prevent
elaboration. A separate injected fault must change the first DMA write
at the recorded cycle, channel and address. Keep the archive, SDK lock,
command logs, system traces, dma-fault/detected.json and passed.json.

Add `--products` for a tree containing Parallax, RISC-V and privileged
products, MMU and FP. This also runs the product gate. To rerun just
the latter on a package containing these tests, use
`bash cpu-lab/tests/compat/products_test.sh "$SDK" C "$NEW_PROJECT"`.
Supply Python 3.11+, Unicorn 2.1.4, Clang and LLD with RISC-V support,
Icarus, vvp and Yosys. It installs the native Parallax operation from an editable
project, checks its decode conflict and runs the front-end and privilege
extension tests. The test edits the fresh project’s front-end bindings and
privileged policy, emits V1 and checks translation faults and CSR events.
The build directory must be separate from package imports.

## Direct imports from an initialized project

Run the following from a checkout against an unchanged SDK and a newly
initialized project. Omit `--system` for the smaller host set. The test
uses the linked directories in place and checks the instance inputs
against the SDK lock.

```sh
python3 -IB "$SDK/install.py" init C "$PROJECT"
python3 -IB cpu-lab/tests/compat/direct_test.py "$SDK" "$PROJECT" "$FRESH_OUTPUT" --system
```
