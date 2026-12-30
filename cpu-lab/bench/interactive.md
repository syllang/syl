# Product and MVP measurement

Use a clean integrated Linux checkout with the release compiler, LSP, test executables and Verilator on one machine. Follow [registration.md](registration.md), including its exclusive measurement window. Use a fresh external directory for each run. This work measures editor and build behavior. The long-run and physical tools cover simulation, synthesis and mapping separately.

## Build and reproduce

On both revisions install the same product test module in `crates/syl_session/src/cutover_tests/product_tests.rs` and its `mod product_tests;` entry in `cutover_tests.rs` if absent. Use the same locked release profile. Keep the compiler, Rust test and language server binaries from each build together. The example runs from the repository root with an absolute output directory.

```sh
cargo build --locked --release --offline -p sylc -p syl_lsp
cargo test --locked --release --offline -p syl_session --lib --no-run
cargo test --locked --release --offline -p sylc --test query_perf_test --no-run
python3 -IB -m unittest discover -s cpu-lab/tests/interactive -p '*test.py'
```

Preserve the release `sylc` from the joint compiler and LSP build before running Cargo test builds. Cargo can emit another `sylc` while building the integration test with different dependency fingerprints. The MVP runner invokes only the session and emit test executables. It never invokes that companion CLI.

Set `SESSION` and `EMIT` to the two executable paths printed by Cargo. Set `BIN` to the release binary directory. Use the chosen package's installation or generated source tree as `BINDING`. It must contain `bindings/v0.syl` for V0, both `bindings/v11.syl` and `bindings/v0.syl` for V11, or `bindings/p0.syl` plus any P extensions for P0 and P. The manual control uses `cpu-lab/manual`. With generated bindings, generate the matching profile in its own directory first. Run all applicable tops separately, once per source set.

```sh
python3 -IB cpu-lab/bench/mvp.py --session "$SESSION" --emit "$EMIT" --output "$OUT/mvp"
python3 -IB cpu-lab/bench/interactive.py --top V11 --binding "$BINDING" \
  --session "$SESSION" --sylc "$BIN/sylc" --lsp "$BIN/syl_lsp" --output "$OUT/V11"
```

Use `--lab` to select a separate source tree containing cores, extensions and packages. Copies of common source files in a binding must match exactly. Inputs are pinned on disk, the editor changes overlays only, and the committed probe never writes to a product. Inspect the tool digests, source revisions, workload selection and host in `lock.json` before pairing runs. Use `--reference` to point at a previous product result with the same inputs, harness and host. A p50 or peak RSS increase over 15% keeps the entire original batch, launches a second serial batch under `rerun` and requires review. Review each trial, including failed runs. Evidence with `--calibrate` takes just one trial per scenario and cannot sign off a gate.

## Measurement boundaries

* Select V0 or V11 for RF0 single issue at latency one and RF1 dual issue at latency three. V11 enables late execution on the second choice. P0 selects RF0 or RF1 at latency three. P selects short generation tags with RF0 or 30-bit tags with RF1.
* The Rust test uses a warmed snapshot for 21 alternating selections. Each selection includes a diagnostic query and concrete instance resolution. It checks every override, compares repeated selections, and revalidates both retained instances.
* Navigation resolves the execution binding from the host through the LSP 21 times in one warmed session. The LSP workspace is the source closure selected by the Rust resolver. For native cells the signature starts at the first contiguous annotation above the cell. Derive that line from the staged binding, then verify the exact target URI and start, coverage of the requested cell name, the open text and version, and the matching request IDs for warmup and all 21 responses. A wrong file or line fails the batch.
* Each successful edit starts a fresh warmed host, changes the ADD4 implementation or the divider's generic signature, and times the update through complete semantic diagnostics. A query counter records actual re-executions. Checks outside the timer require a valid new design and rejection of the old instance. A separate injected duplicate driver must produce the expected diagnostic and two source locations. The session tests retain the repository's test-only query execution logging. Use their timings only against builds with the same logging.
* Each LSP edit starts a fresh server, opens the contribution, verifies a definition, then replaces the body with a conflicting driver or changes the signature to an unknown type. Measure to the matching versioned diagnostic at the edited line. Keep all protocol transcripts. There are 21 trials of each edit in each interface.
* Each of seven fresh processes builds four live hosts with different overlays. Measure VmRSS and VmHWM with all four resident, then recheck each retained instance and reject a stale instance under matching parameters.
* Seven cold processes per configuration run the normal `sylc build` to exit. Verify the concrete top, parameters, physical widths, emitted file list and repeat digests. Run Verilator lint separately, outside the timer. Disk caches stay warm throughout.
* MVP uses the original release tests, measuring seven rounds with one four-snapshot reading, seven cold HWIR samples and seven cold emissions per round. The first round also runs both 50/100-file probes. Each round checks RSS and HWM individually against 40,000 KiB. For each of SESSION.cold_mvp_hwir_us and EMIT.cold_mvp_emit_us, retain the original order of samples_ns and sort a copy. The nearest-index p50 and p95 are the fourth and seventh ordered values. Compare them independently to 31,000,000 and 42,000,000 ns inclusive, before microsecond rounding. Never pool the two stages or different rounds. All raw samples and child process records are retained.
