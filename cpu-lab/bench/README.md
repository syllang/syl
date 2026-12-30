# CPU lab measurement

[Registration](registration.md) sets the original sampling and acceptance gates. Trial artefacts belong outside the checkout.

## Performance

With the pinned release `sylc` first on PATH, run from the repository root.

```sh
python3 -IB cpu-lab/bench/meter.py cpu-lab/bench/baseline.json --root . --output /tmp/syl-baseline
python3 -IB -m unittest discover -s cpu-lab/tests/bench -p '*test.py'
```

The baseline manifest times process launch through exit and verifies saved outputs afterward. Process-cold launches a new executable each time. Host-cold constructs a new AnalysisHost inside the already-running release test process. Both leave the filesystem cache warm. For the historical MVP caps, use the release tests named in [query-driven-perf.md](../../docs/query-driven-perf.md). Set `SYL_PERF_RAW=1` to preserve nanosecond samples. The Linux process peak RSS measures the direct command and is not a process-tree memory total. Four-snapshot gates need the session's own live RSS and HWM. Serial runs with concurrent compilation are calibration evidence only.

Create a version-one manifest with pinned `variants` metadata and a set of named `workloads`. Each workload lists relative input paths, timeout, kind (`short` or `heavy`), and a map from variant name to an argv and optional environment overrides. Each invocation receives a fresh copied input tree and runs with that tree as its working directory. Use `{inputs}` for an explicit path to that tree. Measured entry points can write an independent check's event trace, query counts or mapping data there. Add `outputs` for artefacts to hash, `equal_outputs` for deterministic traces that must match all trials, `required_metrics` for numeric fields that must occur in `metrics.json`, and `caps` for absolute p50_ms, p95_ms or peak_rss_kib ceilings. Tools that emit RTL variants should preserve each emitted file and compare normalized behavioral traces. Record physical constraints, tool versions, release identity, seeds, manual source line counts, and query invalidations along with the candidate-specific manifest. The runner flags p50/RSS changes over 15% against the named `reference`. Run a second serial batch in a new output directory and explain any repeated overrun.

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

Use `pairs.py --gate W2 --candidate C --reference B --require-task V-A --require-task V-B --require-task V-C --output REPORT TRIAL_DIRS...` to summarize complete paired W2 trials. For W4 use `--gate W4` with the matching upstream reference and required product tasks. The report retains incomplete evidence, pairs by task and author, checks counterbalanced task order, and applies the 1.25× ratio to each W4 task's implementation and repair medians. Use `--reference-for-task P2=limi` to pair P2 with limi when the default reference is VexiiRiscv. The independent coordinator must check trial identities and source/evidence provenance before signing off.
