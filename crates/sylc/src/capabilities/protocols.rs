//! Structured inputs and the interactive stream are separate from flags
//! and single-document command reports. Schemas describe the wire shapes.
use serde_json::{Value, json};

pub(super) const SIM_RESPONSE: &str = "api/sim-interactive-response-v1.schema.json";
pub(super) const PROPERTIES: &str = "api/formal-properties-v1.schema.json";

pub(super) fn describe(path: &[&str], info: &mut Value) {
    match path {
        ["sim"] => {
            info["interactive_protocol"] = json!({
                "option": "--interactive", "version": 1, "format": "jsonl",
                "transport": "stdio", "first_event": "ready", "max_in_flight": 1,
                "request_schema_path": "api/sim-interactive-request-v1.schema.json",
                "response_schema_path": SIM_RESPONSE,
                "operations": ["signals", "describe", "step", "peek", "memory", "close"],
                "peek": {"read_only": true, "requires_step": true},
                "memory": {"read_only": true, "address_unit": "word", "requires_step": false},
                "exit_codes": {"close": 0, "clean_eof": 0, "terminal": 1},
                "requires_stdout_eof": true,
                "optional_step_fields": ["logs", "logs_truncated", "warnings", "warnings_truncated"],
                "client_recording": {
                    "kind": "syltest.session", "schema_version": 1,
                    "schema_path": "api/session-record-v1.schema.json",
                },
                "bit_order": "msb_first", "digits": "01xz",
                "max_request_bytes": crate::sim::MAX_INTERACTIVE_BYTES,
            });
        }
        ["test"] => {
            info["plan_input"] = json!({
                "option": "--plan", "schema_version": 1,
                "schema_path": "api/test-plan-v1.schema.json",
                "max_bytes": syl_sim::bench::MAX_PLAN_BYTES,
                "instance": {
                    "mode": "concrete", "must_match": ["resolved_top", "effective_parameters"],
                    "overrides_plan": false,
                },
                "observations": {"field": "observe", "reference_prefix": "@", "read_only": true},
            });
        }
        ["prove" | "cover"] => {
            let kinds = if path == ["cover"] {
                json!(["assert", "assume", "cover"])
            } else {
                json!(["assert", "assume"])
            };
            info["properties_input"] = json!({
                "option": "--properties", "schema_version": 1, "schema_path": PROPERTIES,
                "kinds": kinds, "max_bytes": crate::formal::MAX_PROPERTY_BYTES,
                "sampling": "pre_rising_after_reset",
            });
        }
        _ => {}
    }
}
