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

Use `--only B` or `--only C` for a single-route archive. The test starts
with an empty HOME and the SDK plus system tools in PATH. It verifies the
digest, creates external projects, builds all three hosts, removes and
restores one ADD4 installation on each CPU for B/C and rejects stale replay.
The optional system run checks four core configurations with ADD4 enabled
and disabled, including SRAM fault injection. It needs `iverilog` and
`vvp` installed under /usr/bin or /bin. Results include the command log,
output artifacts, exact package lock and a completion receipt. A receipt
does not cover timing, board operation or the independent usability trials.
