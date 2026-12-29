//! Dispatch chooses the outputs. Conditions in one record are conjunctive.
//! A command may fail before it produces a report, e.g. during analysis.
mod artifacts;
mod verification;

use serde_json::{Value, json};

pub(super) fn describe(path: &[&str]) -> Value {
    match path {
        ["check"] => json!([]),
        ["instance"] => {
            let fields = [
                "schema_version",
                "tool_version",
                "mode",
                "top",
                "module",
                "parameters",
                "defaulted",
                "port_widths",
                "inputs",
                "resources",
            ];
            let version = syl_session::instance::SCHEMA_VERSION;
            let schema = "api/instance-v1.schema.json";
            json!([
                {"stream": "stdout", "format": "json", "when_absent": ["--out"],
                 "schema_version": version, "schema_path": schema, "fields": fields},
                {"stream": "file", "format": "json", "path_arg": "--out", "when_present": ["--out"],
                 "schema_version": version, "schema_path": schema, "fields": fields},
            ])
        }
        ["fix"] => json!([
            text(),
            {"stream": "stdout", "format": "json", "when_present": ["--json"],
             "schema_version": 1, "fields": ["schema_version", "status", "candidate", "verification"],
             "statuses": ["candidate", "verified"], "writes_sources": false,
             "supported_diagnostics": ["E_MIDDLE_DUPLICATE_HARDWARE_DRIVER"],
             "verify_input": {"option": "--verify", "status": "candidate", "stdin": "-",
                              "max_bytes": crate::fix::MAX_CANDIDATE_BYTES},
             "plan_input": {"option": "--plan", "schema_version": 1,
                            "max_bytes": syl_sim::bench::MAX_PLAN_BYTES,
                            "must_target_edited_module": true, "external_memory_files": false,
                            "minimum_concrete_output_observations": 1},
             "candidate_fields": ["schema_version", "kind", "code", "requires", "uri",
                "document_version", "workspace_sha256", "source_sha256", "edited_sha256",
                "module", "output", "primary", "previous", "remove", "expected_text", "new_text"],
             "kinds": ["remove_duplicate_output_drive"],
             "location_fields": ["byte_start", "byte_end", "range"],
             "locations": ["primary", "previous", "remove"],
             "offset_encoding": "utf-8", "range_encoding": "utf-16", "base": 0,
             "end_exclusive": true, "disk_document_version": 0,
             "verification_fields": ["status", "plan_sha256", "top", "seed", "ticks", "cycles",
                                      "assertions", "checks", "observations", "replay"],
             "verification_null_when": "candidate"},
        ]),
        ["init" | "new"] => json!([
            {"stream": "directory", "format": "project", "path_arg": "PATH",
             "files": ["syl.toml", ".gitignore", "src/top.syl"]},
        ]),
        ["fmt"] => json!([
            {"stream": "file", "format": "syl", "in_place": true,
             "path_arg": "FILE_OR_DIR", "when_absent": ["--check"]},
        ]),
        ["capabilities"] => json!([
            text(),
            {"stream": "stdout", "format": "json", "when_present": ["--json"],
             "schema_version": super::SCHEMA_VERSION,
             "fields": ["schema_version", "name", "version", "default_command", "argument_rules",
                        "arguments", "global_arguments", "commands", "diagnostics", "machine", "exit_codes"]},
        ]),
        ["explain"] => json!([
            text(),
            {"stream": "stdout", "format": "json", "when_present": ["--json"],
             "schema_version": crate::explain::SCHEMA_VERSION,
             "fields": ["schema_version", "code", "summary", "suggestion", "example"],
             "example_fields": ["args", "file", "before", "after", "severity"],
             "optional_example_fields": ["supporting_file", "additional_files", "after_args"],
             "supporting_file_fields": ["file", "contents"], "additional_files_type": "array"},
        ]),
        ["csr"] => json!([
            {"stream": "directory", "format": "csr", "path_arg": "--out-dir",
             "when_present": ["--out-dir"], "files": ["<name>.syl", "<name>.h", "<name>.rs", "<name>.md"]},
            {"stream": "directory", "format": "csr", "path_arg": "--out-dir",
             "when_present": ["--out-dir", "--wiring"], "files": ["<name>Wiring.syl"]},
        ]),
        ["deps"] => json!([
            text(),
            {"stream": "stdout", "format": "json", "when_present": ["--json"],
             "schema_version": 1, "fields": ["schema_version", "dependencies", "ip_files", "packages"],
             "package_fields": ["name", "version", "path", "exports", "dependencies", "files", "ip_files"],
             "optional_package_fields": ["git", "rev"], "digest": "sha256"},
            {"stream": "file", "format": "toml", "schema_version": 1,
             "path": "<manifest-dir>/syl.lock", "when_values": {"ACTION": ["update"]},
             "on": "managed_dependencies"},
            {"stream": "directory", "format": "git_snapshot", "path": "<manifest-dir>/.syl/deps",
             "when_values": {"ACTION": ["fetch", "update"]}, "when_absent": ["--offline"],
             "on": "missing_git_snapshot"},
        ]),
        ["inspect"] => json!([
            text(),
            {"stream": "stdout", "format": "json", "when_present": ["--json"],
             "when_absent": ["--focus"],
             "schema_version": 1, "schema_path": "api/inspect-v1.schema.json",
             "fields": ["schema_version", "top", "selected", "hierarchy", "signals", "cdc_edges", "paths", "truncated"]},
            {"stream": "stdout", "format": "json", "when_present": ["--json", "--focus"],
             "schema_version": 2, "schema_path": "api/inspect-v2.schema.json",
             "fields": ["schema_version", "top", "selected", "signals", "paths", "truncated",
                        "hierarchy", "hierarchy_total", "cdc_edges", "cdc_edges_total"],
             "optional_fields": ["page"],
             "page_fields": ["snapshot", "offset", "total", "next", "drivers", "consumers"],
             "max_page_size": syl_session::hardware::MAX_PAGE_SIZE},
        ]),
        ["trace"] => trace(),
        ["test"] => verification::test(),
        ["sim"] => verification::sim(),
        ["prove"] => verification::formal(false),
        ["cover"] => verification::formal(true),
        ["replay"] => verification::replay(),
        ["emit"] => artifacts::emit(),
        ["import-sv"] => artifacts::import(),
        [name @ ("build" | "synth" | "report")] => artifacts::build(name),
        _ => Value::Null,
    }
}

fn text() -> Value {
    json!({"stream": "stdout", "format": "text", "when_absent": ["--json"]})
}

fn trace() -> Value {
    let ordinary = |present: &[&str], absent: &[&str]| {
        json!({
            "stream": "stdout", "format": "json", "when_present": present, "when_absent": absent,
            "schema_version": 1, "schema_path": "api/trace-v1.schema.json", "kind": "syl.trace",
            "fields": ["kind", "schema_version", "top", "sources", "vcd", "at", "signals", "comparison", "mismatch"],
            "timestamp_type": "decimal_string", "failure_diagnostics": ["E_TRACE_MISMATCH"],
        })
    };
    let evidence = |selector: &str| {
        json!({
            "stream": "stdout", "format": "json", "when_present": ["--json", "--compare", selector],
            "schema_version": 1, "schema_path": "api/trace-evidence-v1.schema.json", "kind": "syl.trace-evidence",
            "fields": ["kind", "schema_version", "status", "top", "clock", "sources", "signals", "replay",
                       "assertion", "expectation", "native", "peer", "comparison", "limits"],
            "timestamp_type": "decimal_string",
            "failure_diagnostics": ["E_TRACE_INPUT", "E_TRACE_MISMATCH", "E_TRACE_UNKNOWN"],
        })
    };
    json!([
        text(),
        ordinary(&["--json"], &["--compare"]),
        ordinary(&["--json", "--compare"], &["--witness", "--case"]),
        evidence("--witness"),
        evidence("--case"),
    ])
}
