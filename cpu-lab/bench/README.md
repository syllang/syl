# CPU lab measurement

[Registration](registration.md) sets the original sampling and acceptance gates. Trial artefacts belong outside the checkout.

## Performance

With the pinned release `sylc` first on PATH, run from the repository root.

```sh
python3 -IB cpu-lab/bench/meter.py cpu-lab/bench/baseline.json --root . --output /tmp/syl-baseline
python3 -IB -m unittest discover -s cpu-lab/tests/bench -p '*test.py'
```

The baseline manifest times process launch through exit and verifies saved outputs afterward. Process-cold launches a new executable each time. Host-cold constructs a new AnalysisHost inside the already-running release test process. Both leave the filesystem cache warm. For the historical MVP caps, use the release tests named in [query-driven-perf.md](../../docs/query-driven-perf.md). Set `SYL_PERF_RAW=1` to preserve nanosecond samples. The Linux process peak RSS measures the direct command and is not a process-tree memory total. Four-snapshot gates need the session's own live RSS and HWM. Serial runs with concurrent compilation are calibration evidence only.

Create a version-one manifest with pinned `variants` metadata and a set of named `workloads`. Each workload lists relative input paths, timeout, kind (`short` or `heavy`), and a map from variant name to an argv and optional environment overrides. Each invocation receives a fresh copied input tree and runs with that tree as its working directory. Use `{inputs}` for an explicit path to that tree. Measured entry points can write an independent check's event trace, query counts or mapping data there. Add `outputs` for artefacts to hash, `equal_outputs` for deterministic traces that must match all trials, `required_metrics` for numeric fields that must occur in `metrics.json`, `metrics_file` to locate this file within the copied inputs, `metrics_p95_caps` to gate p95 of the adapter’s in-process observations, and `caps` for absolute p50_ms, p95_ms or peak_rss_kib ceilings. Tools that emit RTL variants should preserve each emitted file and compare normalized behavioral traces. Record physical constraints, tool versions, release identity, seeds, manual source line counts, and query invalidations along with the candidate-specific manifest. The runner flags p50/RSS changes over 15% against the named `reference`. Run a second serial batch in a new output directory and explain any repeated overrun. Resume an interrupted batch with the same command and `--resume`. It validates the manifest, host/tool identity and per-workload source inventory, preserves completed trials, records any interrupted trial as a failure, and finishes remaining trials.

## Developer trials

Use a clean dedicated worktree for each platform and a separate evidence directory. The independent coordinator issues each frozen prompt and publishes the oracle invocation. Authors use `dx.py` in that worktree.

```sh
python3 cpu-lab/bench/dx.py "$EVIDENCE" start --root "$WORKTREE" --question "$PROMPT" --author author-1 --model fixed-model --task V-A --platform B --sequence 1
python3 cpu-lab/bench/dx.py "$EVIDENCE" stage learn
python3 cpu-lab/bench/dx.py "$EVIDENCE" stage implement
python3 cpu-lab/bench/dx.py "$EVIDENCE" run --role oracle -- "$ORACLE"
python3 cpu-lab/bench/dx.py "$EVIDENCE" stage repair
python3 cpu-lab/bench/dx.py "$EVIDENCE" run --role fault -- "$ORACLE"
python3 cpu-lab/bench/dx.py "$EVIDENCE" run --role oracle -- "$ORACLE"
```

The coordinator injects the frozen defect after entry to repair, then the author runs the fault trial and fixes it. Assign roles consistently. Time 21 successful feedback calls with `run --role warm`, log any internal source access with `internal-read` and add `--scheduler` for scheduler-internal reads, and log manual operations performed outside the wrapper with `step`. Close as `pass`, `fail`, or `blocked` with the reason for anomalies and the observed duplicate fact count. Explicit `--attest` flags for `zero_core_edits`, `unique_facts`, and `no_scheduler_reads` require review of the saved edits and activity record. The wrapper records observed runs and self-reports, so author isolation, oracle authenticity, and reference pairing require independent review.

Use `pairs.py --freeze FROZEN_JSON --gate W2 --candidate C --reference B --require-task V-A --require-task V-B --require-task V-C --output REPORT TRIAL_DIRS...` to summarize complete paired W2 trials. For W4 use `--gate W4` with the matching upstream reference and required product tasks. The report retains incomplete evidence, pairs by task and author, checks counterbalanced task order, and applies the 1.25× ratio to each W4 task's implementation and repair medians. Use `--reference-for-task P2=limi` to pair P2 with limi when the default reference is VexiiRiscv. The independent coordinator freezes a JSON file with the fixed `model`, `questions` map from task to prompt digest, and `platforms` map from platform to `revision`, `upstream`, and `tools` (tool path/digest pairs matching `trial.json`). W4 upstream platforms also identify `family` as `limi` or `VexiiRiscv`. Use `dx.py start --upstream` on an upstream trial to record its native workflow and observed duplicate-fact count without applying the candidate's zero-core-edit gate. The coordinator checks raw provenance and public entry points before signing off. Every final oracle pass must match the saved diff. Failed warm samples remain failures even when the author makes later successful attempts.


## Identical xc7 synthesis

For an emitted DUT with a self-contained SystemVerilog file and a resolved Verilog top name, run the following for each variant with the same Yosys executable.

```sh
python3 -B cpu-lab/bench/xc7.py design.sv --top DUT --output /tmp/dut-xc7
```

The flow records flattened mapped primitive counts, RTL size and hashes, and the exact tool and script. BRAM18 equivalents are BRAM18 + 2 × BRAM36. Under `meter.py`, use `--output mapped` and `"metrics_file": "mapped/metrics.json"` to collect the numeric fields. This flow covers mapped resource counts. Route separately under a common device and SDC to measure timing slack and constrained throughput.

## Historical W2 cost runs

Use the [archived W2 tree](../tools/choice/README.md) for the paired cost
commands below. The production tree omits the B generator and its adapter.

Use an integrated, frozen cpu-lab containing the public matrix adapters under `tools/matrix`. Put pinned release paths in `SYLC`, `SYLC_C`, `ASSEMBLY` and `YOSYS`. Generate the six paired workloads, then run from the repository root.

```sh
python3 -B cpu-lab/bench/cost_manifest.py --revision-a "$A_SHA" --revision-b "$B_SHA" --revision-c "$C_SHA" --output /tmp/cost-manifest.json
python3 -IB cpu-lab/bench/meter.py /tmp/cost-manifest.json --root cpu-lab --output /tmp/syl-w2-cost
```

The comparison reuses the trusted public matrix oracle and compiler entry points. Each trial builds the selected profile, checks native against emitted RTL before mapping, and captures the ordered trace. CPU host runs also validate retirement against the independent ISA oracle. Timings separate cold build, feedback via the interactive native simulator, RTL simulation including Icarus compilation, and synthesis. The tool captures authored profile/binding lines and assembly invocations. Pair those records with independent DX observations for actual manual maintenance steps. Per-engine query invalidation requires that engine's instrumentation and is a separate observation.

For editor calibration, copy the input into a clean workspace to avoid unrelated project diagnostics. The spec names a navigation position and expected file/line, plus exact edit anchors and expected diagnostics. Replace the MVP fixture with the frozen S3 fixture for acceptance.

```sh
mkdir -p /tmp/syl-lsp-fixture/examples/mvp
cp examples/mvp/counter.syl /tmp/syl-lsp-fixture/examples/mvp/
python3 -B cpu-lab/bench/lsp_probe.py cpu-lab/bench/lsp_baseline.json --root /tmp/syl-lsp-fixture --lsp /path/to/release/syl_lsp --output /tmp/syl-lsp-baseline
```

The editor probe warms one navigation, then measures 21 calls. Each of 21 edits per kind starts from a fresh warmed server session and checks the expected code on the current document version. LSP transcripts preserve response timestamps, diagnostics and positions. This method does not read unversioned or previous-version notifications as edit feedback.

Use an instrumented opt-in LSP and `--trace-queries` for a separate re-execution batch. The probe marks each request/edit window in the server log and counts query executions. Use the normal release binary and separate output directory for all acceptance timings.

The registered paired COST manifest also routes each checked trial with nextpnr-ecp5. Set `NEXTPNR_ECP5` to the pinned release executable. All hosts use ECP5-85K CABGA756 speed grade 8, one thread, seed 2026 and an identical 25 MHz SDC in out-of-context mode. The report separates synthesis time, route time, routed primitives, worst constrained clock slack and estimated throughput (checked architectural events per simulated cycle times achieved Fmax). DMA counts checked bus requests per cycle. The raw device report preserves utilization and critical timing paths. On successful compact trials the tool hashes and drops rebuildable simulator executables, duplicated RTL, and intermediate netlists. Full inputs, constraints, tool logs, verified events and final timing reports are retained. Failed runs retain their intermediates for diagnosis. Out-of-context timing excludes board I/O.

Run `python3 -B cpu-lab/bench/cost_audit.py --result CAPTURE --lab cpu-lab --output NEW_JSON` after data capture to seal the raw pin deltas for every matched sample. It reads the independent matrix auditor from the same frozen source and reports the raw trace digests, each mismatch, and how many fell before reset or under deasserted transfer signals. Unknown or missing controls keep payload differences visible.

## Symmetric compiler retest

Build matching release tools from each original compiler revision with the same reviewed patch series. Keep the hardware source package, assembler, workloads and tools for native and RTL replay pinned. Set SYLC and SYLC_C to the two new release executables and keep the earlier evidence tree immutable.

Use cost_manifest.py with the same candidate revisions and add the following options.

```sh
--reuse-physical-from FIRST_RESULTS --physical-audit FIRST_RAW_DELTA_REPORT
```

Every sample recompiles, regenerates when the candidate requires it, runs native simulation, and verifies independent and emitted RTL observations. Sample-specific physical evidence references are accepted only when the RTL bytes, design source hash inventory, actual stimulus bytes, configuration, top, seed, full synth and route scripts, SDC, executable digests and options match an earlier successful sealed trial. The new sample retains the old report digests and identity evidence. Any mismatch triggers fresh mapping and routing under the common constraints, with the reason recorded. Earlier tool durations are never included in the new measurement. Report current per-phase timings and compile RSS. Whole-worker timestamps document execution, but reused and freshly routed workers do not form a comparable timing population.

Run cost_retest_audit.py with --prior FIRST_RESULTS, --current PATCHED_RESULTS and --output NEW_JSON for within-candidate phase comparisons. The audit measures compile/simulation medians and maximum compile RSS across releases, checks defined events, and records which physical evidence was measured or cited. Apply the same 15% serial retest rule to flagged phases.
