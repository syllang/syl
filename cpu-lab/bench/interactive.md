# MVP measurement

Follow [registration.md](registration.md) on an isolated Linux host. Use a fresh output directory and the same locked release profile for both revisions.

```sh
cargo build --locked --release --offline -p sylc -p syl_lsp
cargo test --locked --release --offline -p syl_session --lib --no-run
cargo test --locked --release --offline -p sylc --test query_perf_test --no-run
python3 -IB -m unittest discover -s cpu-lab/tests/interactive -p '*test.py'
```

Preserve the release `sylc` from the joint compiler and LSP build before running Cargo test builds. Cargo can emit another `sylc` while building the integration test with different dependency fingerprints. The MVP runner invokes only the session and emit test executables. It never invokes that companion CLI.

Set `SESSION` and `EMIT` to the two executable paths printed by Cargo.

```sh
python3 -IB cpu-lab/bench/mvp.py --session "$SESSION" --emit "$EMIT" --output "$OUT/mvp"
```

* MVP uses the original release tests, measuring seven rounds with one four-snapshot reading, seven cold HWIR samples and seven cold emissions per round. The first round also runs both 50/100-file probes. Each round checks RSS and HWM individually against 40,000 KiB. For each of SESSION.cold_mvp_hwir_us and EMIT.cold_mvp_emit_us, retain the original order of samples_ns and sort a copy. The nearest-index p50 and p95 are the fourth and seventh ordered values. Compare them independently to 31,000,000 and 42,000,000 ns inclusive, before microsecond rounding. Never pool the two stages or different rounds. All raw samples and child process records are retained.
