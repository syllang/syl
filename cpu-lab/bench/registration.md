# CPU lab performance and developer experience registration

Frozen 2026-12-30T23:09:00+08:00, before candidate measurements or task reveal. The signed-off evidence must identify the registration commit. Changes to methodology require a separately dated experiment, with the original results retained.

## Performance

Use this Ryzen 9 7950X Linux host, one serial measurement runner, release builds, locked tools, identical profile, workload, seed 2026, constraints and environment. Record CPU affinity, kernel, load, binary versions and digests, source revisions, raw measurements, input and output digests. Defer acceptance runs with active competing builds. Use process-cold and host-cold runs separately; filesystem caches remain warm. Pair A/B/C trials, rotating initial order, for V0, P0 and DMA at both default and expanded scale. Keep the existing 50/100-source workspace probes and MVP regression gates.

| Scenario | Count | Boundary and gate |
|---|---:|---|
| Warm navigation | 21 | Request to valid navigation result in one warmed session. S3 p95 ≤ 100 ms |
| Body and contribution-signature edits | 21 each | Apply edit to valid diagnostic result in a fresh warmed session per trial. S3 p95 ≤ 500 ms. Record invalidated queries and design results for both edits |
| Configuration switch | 21 | Select configuration to valid diagnostics and bindings in one session. Alternate choices and verify binding isolation |
| Cold compile and emit | 7 | Fresh process to completion with validated emitted RTL, including diagnostics and DRC |
| Four live snapshots | 7 | Measure process VmRSS and VmHWM while all four snapshots are live. Validate semantic isolation |
| Simulation | 7 | Launch to checked completion under identical stimuli without waveforms. Report cycles/s, retired/s, event bytes, and trace equality |
| Synthesis and physical mapping | 7 | Launch to checked extraction of results. Use identical RTL interfaces, constraints, device, vendor/tool version and seed. Compare LUT, FF, BRAM, DSP, worst slack and throughput. Record independent synthesis and place-and-route separately |

MVP absolute gates are unchanged: cold load, diagnostics, HWIR and SV emission p50 ≤ 31,000 μs and p95 ≤ 42,000 μs. Four live MVP snapshots VmRSS and VmHWM both ≤ 40,000 KiB. Report p50 and p95 using the repository's nearest-index convention. For matched workloads, p50 or peak RSS growth over 15% triggers a complete serial rerun and an explanation. Preserve both batches. Keep every timeout, abnormal exit, bad result, and missing metric. A failed trial blocks the scenario and is excluded from successful latency percentiles with its count reported. Never replace a failed trial to obtain a pass. At least one million retired per main profile without waveforms is required for W3 long-run credit. Consider splitting a query only when the same global work takes more than 30% of edit time in both scales and the interaction gate fails. Keep full correctness and DRC checks enabled.

## Paired developer tasks

Reference starts: VexiiRiscv ecbe1e1df2bf1a73fbdf2672d9efa640b84dca88 and limi edf477ab351a471cc0e5e1f3272b2551a2f4f9df. Syl base starts at 0296e999fab1fe3707815d49e243b5d4b457bf2b; lock the actual candidate tips before reveal. Use native public mechanisms on each platform. W2 pairs B and C and keeps A as a manual-cost control. W4 pairs the selected path with the appropriate upstream. Record absolute results when the reference is unavailable and leave the paired gate open.

- V-A installs, moves and removes a SIMD ADD4 execution unit. Verify functional output, selection, and illegal-instruction behavior after removal.
- V-B changes RF read latency and multiply staging. Verify dependency stall and forwarding, then locate one injected cycle mismatch.
- V-C installs a stateful CFU with an access check. Verify access denial, backpressure, and exactly-once effects across cancellation.
- P-A adds an execution unit with two sources and one destination, with dependency wakeup, writeback and retirement checked together.
- P-B changes queue configuration and checks wraparound, recovery, drain, and source location.
- DX repeats one extension across the P2 issue/writeback boundary, the V1 fetch/predictor boundary, and the V2 translation/privilege boundary. Include a privileged effect that commits exactly once and survives replay semantics.

Use at least two isolated authors having no part in candidate or question design. Each performs at least three tasks covering both candidates, in paired trials with opposite orders for each shared task. Freeze model, tools, environment, stock documentation, black-box assertions, seeded defects and reference start before issuing prompts. Fresh worktree and context per run. Track installation, learning, implementation through first black-box pass, and diagnosis through verified repair separately. Include generation, configuration and retries in the applicable phase. Preserve command feedback, raw diff, changed files, manual steps, duplicate facts, internal source reads, and monotonic timestamps. Warm feedback uses 21 observations and p95.

Both W2 candidate usability and W4 tasks require zero core edits at advertised extension points, one declaration per fact, and no scheduler-internal reads to locate the fault. W4 per-task medians of implementation and diagnosis-to-repair must each be at most 1.25× the paired upstream median. Failed runs do not count as wins and must be attributed to capability, diagnostic quality, latency or documentation. Missing runs and missing upstream results cannot satisfy the gate. A successful cost comparison does not replace correctness, mutation or review evidence.
