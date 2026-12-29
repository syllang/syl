//! RTL, software bindings and hardware reports. A filename resolves under
//! the directory selected by path_arg. External tools own their raw formats.
use super::text;
use crate::source_map;
use serde_json::{Value, json};

fn source_map() -> Value {
    json!({
        "stream": "file", "format": "json", "path_arg": "--source-map", "when_present": ["--source-map"],
        "schema_version": source_map::VERSION, "kind": source_map::KIND,
        "fields": ["kind", "schema_version", "top", "mode", "parameters", "source_comments", "layout", "output", "sources", "modules"],
        "layouts": ["combined", "split"],
        "location": {"byte_base": 0, "line_base": 0, "column_base": 0, "column_unit": "utf16", "end_exclusive": true},
    })
}

pub(super) fn emit() -> Value {
    json!([
        {"stream": "stdout", "format": "systemverilog", "when_absent": ["--out", "--out-dir"]},
        {"stream": "file", "format": "systemverilog", "path_arg": "--out", "when_present": ["--out"]},
        {"stream": "directory", "format": "systemverilog", "path_arg": "--out-dir", "when_present": ["--out-dir"]},
        {"stream": "file", "format": "filelist", "path_arg": "--filelist",
         "when_present": ["--out-dir"], "default": "<out-dir>/filelist.f"},
        source_map(),
    ])
}

pub(super) fn import() -> Value {
    json!([
        {"stream": "directory", "format": "sv_binding", "path_arg": "--out-dir",
         "when_absent": ["--check"], "files": ["<cell>.syl", "<cell>.sv"]},
        {"stream": "file", "format": "json", "path_arg": "--out-dir", "filename": "<cell>.json",
         "when_absent": ["--check"], "schema_version": 1,
         "fields": ["schema_version", "abi", "sources", "declaration", "adapter"],
         "abi_fields": ["module", "cell", "domain", "parameters", "ports"],
         "artifact_fields": ["path", "sha256"]},
    ])
}

pub(super) fn build(name: &str) -> Value {
    let mut report = json!({
        "stream": "stdout", "format": "json", "when_present": ["--json"], "schema_version": 1,
        "fields": ["schema_version", "top", "mode", "parameters", "modules", "filelist", "interface", "board", "synthesis", "place_route"],
        "optional_fields": ["bindings", "memory_images"],
        "nullable": ["board", "synthesis", "place_route"],
        "modes": ["template", "concrete"],
        "parameter_values": ["decimal_string", "boolean"],
        "concrete_port_fields": ["width_expr", "effective_width"],
        "interface_fields": ["canonical_path", "documentation", "parameters", "ports"],
        "synthesis_fields": ["target", "yosys", "parameters", "port_widths", "memories", "rtl_path", "resources", "cells", "warnings"],
        "place_route_fields": ["nextpnr", "seed", "utilization", "timing", "warnings"],
    });
    let mut outputs = vec![text()];
    if name == "report" {
        report["when_absent"] = json!(["--compare"]);
        outputs.push(report.clone());
        report.as_object_mut().unwrap().remove("when_absent");
        report["when_present"] = json!(["--json", "--compare"]);
        report["fields"]
            .as_array_mut()
            .unwrap()
            .push(json!("delta"));
        report["delta_fields"] = json!([
            "previous_yosys",
            "previous_parameters",
            "resources",
            "memory_bits",
            "changed_cells"
        ]);
        outputs.push(report);
        return Value::Array(outputs);
    }
    outputs.push(report.clone());
    report.as_object_mut().unwrap().remove("when_present");
    report["stream"] = json!("file");
    report["path_arg"] = json!("--out-dir");
    report["filename"] = json!("report.json");
    outputs.extend([
        report,
        source_map(),
        json!({"stream": "directory", "format": "rtl_bundle", "path_arg": "--out-dir",
               "files": ["filelist.f", "interface.md"], "additional_files_from": ["filelist", "memory_images[].file"]}),
        json!({"stream": "directory", "format": "board", "path_arg": "--out-dir",
               "when_present": ["--board"], "files": ["board.toml", "board.pcf", "board.sdc"]}),
    ]);
    if name == "synth" {
        outputs.extend([
            json!({"stream": "directory", "format": "yosys", "path_arg": "--out-dir",
                   "files": ["synth.ys", "rtl.json", "rtl-path.txt", "netlist.json", "yosys.log"]}),
            json!({"stream": "directory", "format": "nextpnr", "path_arg": "--out-dir",
                   "when_present": ["--place-route"], "files": ["routed.asc", "route.json", "nextpnr.log"]}),
        ]);
    }
    Value::Array(outputs)
}
