//! Constraints that are not represented by the arity of a single option.
use super::name;
use clap::Command;
use serde_json::{Value, json};

pub(super) fn describe(path: &[&str], command: &Command, info: &mut Value) {
    let mut groups = Vec::new();
    for mut group in command.get_groups().cloned() {
        if !group.is_required_set() && group.is_multiple() {
            continue;
        }
        let names: Vec<_> = group
            .get_args()
            .filter_map(|id| {
                command
                    .get_arguments()
                    .find(|a| a.get_id() == id && !a.is_hide_set())
            })
            .map(name)
            .collect();
        if !names.is_empty() {
            groups.push(json!({
                "arguments": names,
                "required": group.is_required_set(),
                "multiple": group.is_multiple(),
            }));
        }
    }
    if !groups.is_empty() {
        info["argument_groups"] = json!(groups);
    }

    // Clap exposes conflicts and groups, but not Arg::requires. The parser
    // tests exercise each declared dependency in both directions.
    let requires = match path {
        ["check"] => json!({"--param": "--top"}),
        ["replay"] => json!({"--compare-source": "--case"}),
        ["inspect"] => json!({
            "--focus": "--signal", "--page-size": "--focus", "--cursor": "--page-size",
        }),
        ["csr"] => json!({"--wiring": "--out-dir"}),
        ["test"] => json!({
            "--seed": "--plan", "--replay": "--plan", "--failure-vcd": "--plan",
            "--case-out": "--plan",
        }),
        ["trace"] => json!({
            "--changes": "--signal",
            "--compare-scope": "--compare", "--by-tick": "--compare",
            "--clock": "--compare", "--context": "--compare", "--edge": "--clock",
        }),
        _ => Value::Null,
    };
    if !requires.is_null() {
        info["requires"] = requires;
    }
    if path == ["test"] {
        info["requires_any"] = json!({"--minimize": ["--replay", "--case-out"]});
    }
    if path == ["trace"] {
        info["requires_any"] = json!({
            "--source-map": ["--top", "--instance", "--case"],
            "--param": ["--top", "--case"],
        });
    }
    if path == ["replay"] {
        info["required_unless_any"] = json!({"--top": ["--instance", "--case"]});
    }

    if path == ["sim"] {
        info["required_unless_any"] = json!({"INPUT": ["--manifest", "--instance"]});
    }

    // Keep usage errors (exit 2) distinct from checks in dispatch (exit 1).
    let runtime = match path {
        ["emit"] => json!({"requires": {"--filelist": "--out-dir", "--param": "--top"}}),
        ["fix"] => json!({"requires": {"--verify": "--plan", "--plan": "--verify"}}),
        ["import-sv"] => json!({"requires": {"--domain": "--clock", "--reset": "--clock"}}),
        ["synth"] => json!({"requires": {"--place-route": "--board"}}),
        ["test"] => json!({"requires": {"--instance": "--plan"}}),
        ["cover"] => json!({
            "required_any": ["--goal", "--cover-stream", "--properties"],
            "exactly_one_goal": {
                "options": ["--goal", "--cover-stream"],
                "file_arg": "--properties", "property_kind": "cover",
            },
        }),
        ["trace"] => json!({"requires_any": {
            "FILE_OR_DIR": ["--top", "--instance", "--case"], "--manifest": ["--top", "--instance", "--case"],
            "--no-std": ["--top", "--instance", "--case"], "--std-root": ["--top", "--instance", "--case"],
            "--package-root": ["--top", "--instance", "--case"], "--witness": ["--top", "--instance"],
            "--resource": ["--top", "--instance", "--case"],
        }, "conditional_requires": [
            {"when_present": ["--witness", "--compare"], "requires": ["--clock"]},
            {"when_present": ["--case", "--compare"], "requires": ["--clock"]},
        ], "value_restrictions": [{
            "when_any": ["--witness", "--case"], "allowed_values": {"--edge": ["rising"]},
        }]}),
        ["sim"] => json!({
            "requires_any": {"--model-timeout-ms": ["--extern-model", "--reference-model"]},
            "conflicts": [
                [["--interactive"], ["--machine"]],
                [["--gpu-cache-dir"], ["--no-gpu-cache"]],
                [["--stimulus", "--vcd", "--extern-model", "--reference-model"],
                 ["--replay-vcd", "--seed", "--batch", "--threads", "--cpu-mode",
                  "--gpu-mode", "--gpu-cache-dir", "--no-gpu-cache"]],
            ],
            "value_restrictions": [{
                "when_any": ["--extern-model", "--reference-model"],
                "allowed_values": {"--backend": ["auto", "cpu-ref"]},
            }],
        }),
        _ => Value::Null,
    };
    if !runtime.is_null() {
        info["runtime_constraints"] = runtime;
    }
    // Model traffic uses private child pipes, independent of CLI stdout.
    if path == ["sim"] {
        info["model_protocol"] = json!({
            "format": "jsonl", "version": 1, "transport": "child_stdio",
            "roles": {"--extern-model": "extern", "--reference-model": "reference"},
            "request_fields": ["version", "seq", "op"],
            "operation_fields": {
                "init": ["role", "path", "module", "parameters", "ports"],
                "eval": ["inputs", "clock_changes"], "finish": [],
            },
            "reference_eval_fields": ["sample"],
            "sample_fields": ["step", "phase", "cycle", "time"],
            "reply_fields": ["version", "seq", "outputs"],
            "error_reply_fields": ["version", "seq", "error"],
            "bit_order": "msb_first", "digits": "01xz",
        });
    }
}
