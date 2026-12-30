# DX coordinator runbook

Preparation is offline. This document grants no permission to start a timed
run. The analyst retains all paths, contracts, manifests and logs below.
Only the short author card and the assigned prompt cross the boundary.

## Launch order after 09

1. Archive the 09 decision, rejected snapshots, reviews and the exact chosen
   release. Check W2 UX disposition and any repeats separately. Verify the
   W3 integrated sources, package installation, event replay and DBG source
   mapping. Check the DX prerequisites P2, V2 (including V1, V2a and V2b),
   V3, DBG, UX, RP and RV with the coordinator. P3 hardware remains a
   separate FINAL gate.
2. Package the selected path with --products. Confirm a fresh downstream
   install has the real Parallax issue/writeback package, V1 predictor and
   word provider, V2 translation policy and commit-qualified CSR effect.
   Match the testbenches to that SDK. Record product, compiler, assembly,
   documentation and host revisions. Exercise the advertised path and
   inspect generated active bindings on the actual cores. A different
   backend selected through a fallback invalidates the comparison.
3. Rebuild both locked Scala baselines using the README, preserving the
   original source trees, compatibility patch, classpaths and logs. Resolve
   the JDK, sbt, pinned Scala/SpinalHDL dependencies, Clang/LLD, Icarus
   and vvp before author access. Check writable build space, scheduler
   affinity, reset initialization and the whole public calibration.
   Unavailable upstream leaves only absolute observations. Keep the
   missing JNA VM, vendor IP and board evidence separately visible.
4. Calibrate each independent oracle and defect pair under isolation.
   Rehearse the tool path checks and negative controls before reveal.
   Freeze names, author eligibility, model, opposite order, installed docs,
   environment, prompt bytes, defects and tool identities. Record the
   digest outside the mutable launch directory. Obtain an explicit START
   from the coordinator and reserve quiet machine time.
5. Allocate a clean worktree and a fresh, empty context per trial. Keep the
   two logical authors and analyst distinct. Never inherit solution history,
   previous trial context, private question tree or coordinator messages.
   Before the next platform, seal the previous trial including failed attempts.
   Verify the same prompt digest on both platforms for both authors.
6. Run the registered four phases. Review under isolation. Use audit.py
   from the same frozen bench tree. Give the independent reviewer the
   redacted summary and controlled replay evidence after all authors finish.
   No timed result bypasses the independent acceptance or outstanding gates.

## Preflight and evidence paths

Use exactly the shell environment selected at freeze. Set DX_ROOT to the
absolute integrated cpu-lab path and use the same resolved Python binary.
SYLC and bare sylc must select the identical executable under SDK/bin,
including any necessary SDK-provided mapping for the chosen route.
IVERILOG and VVP must resolve to the actual bare commands used by the
benches. Do not let a login shell, working directory or task-local script
change PATH. Archive version output and invocation records independently.
Run under the same execution environment used for dx.py and its children.

```bash
umask 077
export DX_ROOT="$(realpath "$lab")"
py=$(realpath "$(command -v python3)")
"$py" -IB "$u/guard.py" --freeze "$d/freeze.json" --sha256 "$SEALED_SHA256" \
    --private "$BUNDLE" --contract "$CONTRACT" --root "$TREE" --platform "$PLATFORM" \
    --lock "$PLATFORM_LOCK" --output "$RECEIPT"
```

The receipt must be new and outside the worktree. PLATFORM_LOCK is the
installed SDK lock or the matching generated upstream lock. Compare the
preflight receipt with trial.json immediately after dx.py start. Move the
receipt into the new evidence folder as preflight.json. Start evidence
folders only through dx.py. Pin the archive of dx.py, meter.py and pairs.py
as a unit. A path with identical version text can still have a different
digest. Repeat the tool check on any runner change before issuing work.
Keep the exact start time, context identifier, isolation checks and launch
approval in observation.log. Never issue the next prompt on a mismatch.

## Paired fault contract

Keep CONTRACT outside the sealed bundle and all author roots. Supply one
row per registered task. Each row identifies the same intended change to
observable behavior on the two platforms. The following fragment is a
schema illustration with placeholders, never usable evidence.

```json
{
  "P2": {
    "effect": "<single paired semantic change>",
    "signatures": {
      "Syl": ["<sha256 of exact rejection line>"],
      "limi": ["<sha256 of exact rejection line>"]
    }
  }
}
```

Use VexiiRiscv for the three other reference rows. Before freeze, compare
the active operation or policy, affected transaction, first divergence,
unchanged controls and repair obligation. Reject unrelated mutations even
when both platforms detect them. Reproduce the intended fault in isolated
calibration, retain its trace and hash the last stderr line without its
line terminator. Only exact predeclared semantic ValueError lines qualify.
No wildcard, broad exit-code match or post-reveal extension of the list.
Keep the original bundle read-only. If a frozen change cannot apply uniquely
or the corresponding signature cannot be established, stop that trial,
retain evidence and escalate the mismatch. Never silently substitute a
different change or count a compilation failure as diagnosis.

Only the coordinator runs the oracle and the injector. Use dx.py run
with role oracle or fault and this exact command shape. Add --lock and the
frozen upstream lock path on Scala only. For warm append --warm last and
reuse the repaired build directory. Every other attempt uses a new WORK.

```bash
"$py" -IB "$BUNDLE/test_oracle.py" --task "$TASK" --platform "$PLATFORM" \
    --project "$TREE" --lab "$DX_ROOT" --work "$WORK"
```

Keep the full argv and raw output inaccessible to authors. Relay only
the current allowed diagnostic without hidden paths, expectations,
injection recipe or other task names. Do not print an oracle traceback in
the author context. Seal implementation.diff before the coordinator applies
the private injection in repair. Record its exact patch and source hash,
the single failed fault observation, the corrected pass and the 21 warm
observations. Inspect the effective configuration after repair. Reject
inactive duplicate declarations, stale generated products or short circuits
as appropriate to the registered criteria. Count declarations from the
active build, keeping unused material in the raw edit inventory.

## Author card

Send only the filled card below in the new isolated author context.
Release the current prompt at entry to its trial. No sibling prompts,
other authors, analyst workspace, tool logs or answer keys are included.

> Your assigned project is TREE. Use DOCS and the approved commands in
> COMMANDS for this platform. Work only inside the assigned project.
> Record installation, learning, implementation and repair separately.
> Report all commands, failed attempts, manual steps, files consulted,
> duplicate facts and any internal source access. Ask the coordinator for
> the next oracle observation when ready. Keep build products outside the
> tracked sources. Do not inspect other trials, the recording workspace,
> hidden tests, injected changes via history or snapshots, or scheduler
> internals. Report accidental disclosure immediately and stop editing.
> Return your changed files, declaration locations, diagnostics and any
> unresolved limitations. The coordinator independently reviews the work.

## Observer reconciliation and failure retention

Capture observations as they happen. Check the first and final source
snapshots, every read and manual step, emitted bindings and replay result
against the author report. Record the actual facts before closing with
dx.py. Keep disagreements visible. Never replace an original self-report
or edit a closed result. A disputed result remains incomplete pending
independent adjudication and an explicitly authorized new batch.

Write review.json inside the restricted trial folder after close. Use
actual observed values in the same list formats as result.json. Internal
reads and manual steps include their original event timestamps. Include
all evidence paths and the observer's rationale in observation.log.
The defaults below deliberately cannot pass.

```json
{
  "reviewer": "", "effect": "", "notes": "",
  "result_sha256": "", "preflight_sha256": "", "observation_sha256": "",
  "isolation": false, "equivalent_fault": false, "active_bindings": false,
  "final_replay": false, "record_matches": false,
  "duplicate_fact_count": null, "changed_files": [],
  "internal_source_reads": [], "manual_steps": []
}
```

For a preflight or isolation failure before start, preserve the failed
command, status, stdout, stderr, environment digests and UTC in a separate
incident directory. For an active trial preserve all reports, access
records, raw diffs, generated files, first differing event, timing and exit
status. Close as failed or blocked with an anomaly when possible. Include
recorder errors that occurred before an event was appended. Archive all
affected trials and any later supplementary batch separately. Send no
further prompt until the coordinator resolves contamination. Never report
an absent measurement as a win. Share only reviewed summary.json outside
the restricted analysis area. pairs.json and restricted-review.log may
contain author details.
