//! Test verdicts and formal results can accompany nonzero exits. Exported
//! stimulus arrays are inputs for sim, distinct from standalone witnesses.
use super::{super::protocols, text};
use serde_json::{Value, json};

pub(super) fn test() -> Value {
    let case_fields = [
        "name",
        "status",
        "cycles",
        "elapsed_us",
        "failure_cycle",
        "message",
        "logs",
    ];
    json!([
        text(),
        {"stream": "stdout", "format": "json", "when_present": ["--json"], "when_absent": ["--plan", "--machine"],
         "schema_version": null, "fields": ["tests", "passed", "failed", "reset_cycles"],
         "case_fields": case_fields, "statuses": ["PASS", "FAIL"], "failure_diagnostics": ["E_TEST"]},
        {"stream": "stdout", "format": "json", "when_present": ["--json", "--machine"], "when_absent": ["--plan"],
         "schema_version": crate::runner::SCHEMA_VERSION, "schema_path": "api/native-test-v1.schema.json",
         "fields": ["schema_version", "status", "tests", "passed", "failed", "reset_cycles"],
         "case_fields": case_fields, "case_statuses": ["PASS", "FAIL"],
         "statuses": ["PASS", "FAIL", "NO_TESTS"], "success_statuses": ["PASS"],
         "failure_diagnostics_by_status": {"FAIL": "E_TEST", "NO_TESTS": "E_TEST"}},
        {"stream": "stdout", "format": "json", "when_present": ["--json", "--plan"],
         "schema_version": 1,
         "fields": ["schema_version", "top", "params", "seed", "status", "ticks", "cycles", "checks",
                    "assertions", "monitors", "scoreboards", "coverage", "logs", "omitted_logs", "failure", "replay"],
         "optional_fields": ["observations"],
         "observation_fields": ["path", "width", "value", "tick", "cycle", "phase"],
         "observation_phases": ["drive", "pre", "rising", "falling", "post"],
         "statuses": ["PASS", "FAIL"], "nullable": ["failure", "replay"],
         "failure_fields": ["code", "step", "iteration", "tick", "cycle", "phase", "message", "path",
                            "observer", "transaction", "expected", "observed"],
         "failure_diagnostic_field": "failure.code",
         "replay_fields": ["kind", "cycle", "original_steps", "steps", "attempts", "budget_exhausted"],
         "replay_kinds": ["pass", "plan_only", "assertion", "mismatch"],
         "scoreboard_fields": ["expected", "observed", "matched"], "coverage_fields": ["hits", "min_hits"]},
        {"stream": "file", "format": "json", "path_arg": "--replay", "when_present": ["--replay"],
         "schema_version": null, "type": "array", "optional_item_fields": ["drive", "clocks", "expect"],
         "consumer": ["sim", "--stimulus"]},
        {"stream": "file", "format": "json", "path_arg": "--case-out", "when_present": ["--case-out"],
         "schema_version": 1, "type": "object", "schema_path": "api/test-case-v1.schema.json",
         "fields": ["schema_version", "instance", "instance_sha256", "memory_sha256", "top", "seed", "plan_sha256",
                    "kind", "original_steps", "replay_cycle", "expected", "stimulus", "sha256"],
         "optional_fields": ["plan_json"], "kinds": ["pass", "plan_only", "assertion", "mismatch"],
         "consumer": ["replay", "--case"]},
        {"stream": "file", "format": "vcd", "path_arg": "--failure-vcd", "when_present": ["--failure-vcd"],
         "on": "plan_failure"},
    ])
}

pub(super) fn sim() -> Value {
    json!([
        {"stream": "stdout", "format": "text", "when_absent": ["--interactive"]},
        {"stream": "stdout", "format": "jsonl", "when_present": ["--interactive"],
         "schema_version": 1, "schema_path": protocols::SIM_RESPONSE},
        {"stream": "file", "format": "vcd", "path_arg": "--vcd", "when_present": ["--vcd"]},
        {"stream": "file", "format": "vcd", "path_arg": "--replay-vcd",
         "when_present": ["--replay-vcd"], "on": "batch_assertion_failure"},
        {"stream": "directory", "format": "cuda_cache", "path_arg": "--gpu-cache-dir",
         "when_absent": ["--no-gpu-cache"], "on": "cuda_compilation"},
    ])
}

pub(super) fn formal(cover: bool) -> Value {
    let mut failures = json!({
        "failed": "E_FORMAL_ASSERTION", "unknown": "E_FORMAL_UNKNOWN", "timeout": "E_FORMAL_TIMEOUT",
        "missing_tool": "E_FORMAL_TOOL", "error": "E_FORMAL_ENGINE",
    });
    if cover {
        failures["unreached"] = json!("E_FORMAL_UNREACHED");
    }
    let success = if cover {
        json!(["covered"])
    } else {
        json!(["proved", "bounded"])
    };
    let mut result = json!({
        "format": "json", "schema_version": 1,
        "fields": ["schema_version", "engine", "initial_state", "mode", "top", "module", "parameters",
                   "environment", "assertions", "goal", "depth", "solver_depth", "solver", "timeout_seconds",
                   "status", "message"],
        "environment_fields": ["clock", "synchronous_reset", "hold_valid_and_payload_after_stall"],
        "optional_fields": ["solver_witness", "native_replay", "properties", "properties_sha256"],
        "native_replay_statuses": ["reproduced", "unavailable"],
        "success_statuses": success, "failure_diagnostics_by_status": failures,
    });
    if cover {
        result["goal_fields_by_kind"] = json!({
            "output_high": ["kind", "port"],
            "stall_then_transfer": ["kind", "stream"],
            "property": ["kind", "name"],
        });
        result["optional_fields"].as_array_mut().unwrap().extend([
            json!("cover_cycle"),
            json!("unspecified_initial_memory_bits"),
        ]);
    }
    let mut file = result.clone();
    file["stream"] = json!("file");
    file["path_arg"] = json!("--out-dir");
    file["filename"] = json!("result.json");
    result["stream"] = json!("stdout");
    result["when_present"] = json!(["--json"]);
    result["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!("out_dir"));
    json!([
        text(), result, file,
        {"stream": "directory", "format": "sby", "path_arg": "--out-dir", "must_be_new": true,
         "default": "target/syl-formal/<module>-<mode>-<index>",
         "files": ["design.sv", "harness.sv", "formal.sby"], "optional_files": ["sby.log", "sby-version.log", "run/"]},
        {"stream": "file", "format": "json", "path_arg": "--out-dir", "filename": "properties.json",
         "when_present": ["--properties"], "schema_version": 1, "schema_path": protocols::PROPERTIES,
         "fields": ["schema_version", "properties"]},
        {"stream": "file", "format": "json", "path_arg": "--out-dir", "filename": "counterexample.json",
         "on": "native_replay_reproduced", "schema_version": 1,
         "fields": ["schema_version", "top", "parameters", "environment", "expected", "witness"],
         "optional_fields": ["properties"],
         "consumer": ["replay", "--witness"]},
        {"stream": "file", "format": "json", "path_arg": "--out-dir", "filename": "stimulus.json",
         "on": "native_replay_reproduced", "schema_version": null, "type": "array",
         "item_fields": ["drive", "clocks"], "consumer": ["sim", "--stimulus"]},
    ])
}

pub(super) fn replay() -> Value {
    json!([
        {"stream": "stdout", "format": "text", "when_absent": ["--json"], "on": "reproduced"},
        {"stream": "stdout", "format": "json", "when_present": ["--json"], "when_absent": ["--case"], "schema_version": 1,
         "fields": ["schema_version", "mode", "top", "status"],
         "success_statuses": ["reproduced"],
         "success_fields": ["failure", "sampled_ports", "witness_steps", "stimulus_steps", "ignored_symbolic_drivers"],
         "failure_fields": ["message"],
         "failure_diagnostics_by_status": {"mismatch": "E_REPLAY_MISMATCH", "invalid": "E_REPLAY_INPUT", "error": null}},
        {"stream": "stdout", "format": "json", "when_present": ["--json", "--case"], "schema_version": 1,
         "fields": ["schema_version", "mode", "status", "message", "top", "seed", "kind", "instance_sha256",
                    "original_cycle", "replay_cycle", "expected", "observed"],
         "success_statuses": ["reproduced"],
         "failure_diagnostics_by_status": {
              "input_mismatch": "E_REPLAY_MISMATCH", "passed": "E_REPLAY_MISMATCH",
              "different_failure": "E_REPLAY_MISMATCH", "unreplayable": "E_REPLAY_MISMATCH",
              "invalid": "E_REPLAY_INPUT", "error": null}},
        {"stream": "file", "format": "json", "path_arg": "--stimulus-out", "when_present": ["--stimulus-out"],
         "when_absent": ["--case"],
         "on": "reproduced", "schema_version": null, "type": "array", "item_fields": ["drive", "clocks"],
         "consumer": ["sim", "--stimulus"]},
        {"stream": "file", "format": "json", "path_arg": "--stimulus-out", "when_present": ["--stimulus-out", "--case"],
         "on": "reproduced", "schema_version": null, "type": "array", "optional_item_fields": ["drive", "clocks", "expect"],
         "consumer": ["sim", "--stimulus"]},
        {"stream": "file", "format": "vcd", "path_arg": "--vcd", "when_present": ["--vcd"], "on": "reproduced"},
    ])
}
