#[path = "support/packed_test.rs"]
mod packed;

use packed::simulation_dir::{SimulationDir, run};
use serde_json::json;
use std::{fs, process::Command};

const STAGE: &str = r#"
use std.stage.Stage
use std.pipeline.map_stage

cell Top(up: in Stage<UInt<8>>.sink,
         mapped_payload: in UInt<8>, mapped_payload_0: in UInt<8>, mapped_ready: in Bit,
         copy: out UInt<8>, ready_copy: out Bit) -> down: Stage<UInt<8>>.source {
    let mapped = place map_stage<UInt<8>, UInt<8>>(up: up, mapped_payload: mapped_payload)
    copy := mapped_payload_0
    ready_copy := mapped_ready
    down.valid := mapped.valid
    down.payload := mapped.payload
    mapped.ready := down.ready
    mapped.cancel := down.cancel
}
"#;

fn stages() -> [String; 2] {
    [STAGE.into(), STAGE.replace("= place ", "= inplace ")]
}

#[test]
fn map_stage_keeps_forward_and_reverse_fields_independent_of_caller_ports() {
    let vectors: Vec<_> = (0..16)
        .map(|i| {
            json!({
                "drive": {"up_payload": 31, "up_valid": i & 1,
                          "mapped_payload": 240 + i, "mapped_payload_0": i, "mapped_ready": i >> 3,
                          "down_ready": (i >> 1) & 1, "down_cancel": (i >> 2) & 1},
                "expect": {"copy": i, "ready_copy": i >> 3, "down_payload": 240 + i,
                           "down_valid": i & 1, "up_ready": (i >> 1) & 1, "up_cancel": (i >> 2) & 1}
            })
        })
        .collect();
    for source in stages() {
        packed::verify(
            &source,
            &vectors,
            r#"module bench;
                bit [7:0] up_payload, mapped_payload, mapped_payload_0;
                bit up_valid, mapped_ready, down_ready, down_cancel;
                wire [7:0] down_payload, copy;
                wire down_valid, up_ready, up_cancel, ready_copy;
                Top dut(.*);
                initial begin
                    for (int i = 0; i < 16; ++i) begin
                        up_payload = 31;
                        mapped_payload = 240 + i;
                        mapped_payload_0 = i;
                        {mapped_ready, down_cancel, down_ready, up_valid} = i[3:0];
                        #1;
                        if (down_payload !== mapped_payload || copy !== mapped_payload_0 ||
                            {ready_copy, up_cancel, up_ready, down_valid} !== i[3:0])
                            $fatal(1, "aliased stage field on vector %0d", i);
                    end
                    $finish;
                end
            endmodule"#,
        );
    }
}

#[test]
fn inspection_preserves_dotted_source_fields_and_public_port_spellings() {
    let work = SimulationDir::new("stage_fields");
    for source in stages() {
        fs::write(work.0.join("top.syl"), source).unwrap();
        let output = run(
            Command::new(env!("CARGO_BIN_EXE_sylc"))
                .current_dir(&work.0)
                .args(["inspect", "top.syl", "--top", "Top", "--json"]),
            "inspect stage fields",
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let signals = report["signals"].as_array().unwrap();
        let physical = |path: &str| {
            signals.iter().find(|s| s["id"] == path).unwrap()["physical_name"]
                .as_str()
                .unwrap()
        };
        for name in ["mapped_payload", "mapped_payload_0", "mapped_ready"] {
            assert_eq!(physical(&format!("Top.{name}")), name);
            assert_ne!(physical("Top.mapped.payload"), name);
            assert_ne!(physical("Top.mapped.ready"), name);
        }
        assert_eq!(physical("Top.mapped.valid"), "mapped_valid");
    }
}

#[test]
fn feedback_through_a_renamed_field_still_forms_a_cycle() {
    for source in stages() {
        let feedback = source
            .replace("let mapped", "signal feedback: UInt<8>\n    let mapped")
            .replace(
                "mapped_payload: mapped_payload)",
                "mapped_payload: feedback)\n    feedback := mapped.payload",
            );
        packed::reject(&feedback, "E_MIDDLE_COMBINATIONAL_CYCLE");
    }
}

#[test]
fn flattened_ports_inline_locals_and_prior_numbered_fields_keep_distinct_drivers() {
    let source = r#"
interface Bus {
    payload: Bit
    view sink { in payload }
    view source { out payload }
}
interface Pair {
    payload_0: Bit
    payload: Bit
    view source { out payload_0 out payload }
}
cell Fuse(src: in Bit) -> result: Bus.source {
    signal payload: Bit := not src
    signal relay_payload: Bit := payload
    result.payload := relay_payload
}
cell Top(up: in Bus.sink, mapped_payload: in Bit, a_payload: in Bit,
         Fuse_0_payload: in Bit, first: out Bit, second: out Bit, third: out Bit) {
    place Fuse(src: Fuse_0_payload)
    signal up_payload: Bit := not up.payload
    let mapped = inplace Fuse(src: mapped_payload)
    signal mapped_relay: Bus.source
    mapped_relay.payload := mapped.payload
    signal a: Pair.source
    a.payload_0 := a_payload
    a.payload := not a.payload_0
    first := up_payload
    second := mapped_relay.payload
    third := a.payload
}
"#;
    let vectors: Vec<_> = (0..8)
        .map(|i| {
            json!({
                "drive": {"up_payload": i & 1, "mapped_payload": (i >> 1) & 1,
                          "a_payload": i >> 2, "Fuse_0_payload": i & 1},
                "expect": {"first": 1 - (i & 1), "second": 1 - ((i >> 1) & 1), "third": 1 - (i >> 2)}
            })
        })
        .collect();
    packed::verify(
        source,
        &vectors,
        r#"module bench;
            bit up_payload, mapped_payload, a_payload, Fuse_0_payload;
            wire first, second, third;
            Top dut(.*);
            initial begin
                for (int i = 0; i < 8; ++i) begin
                    {a_payload, mapped_payload, up_payload} = i[2:0];
                    Fuse_0_payload = i[0];
                    #1;
                    if ({third, second, first} !== ~i[2:0])
                        $fatal(1, "aliased wire on vector %0d", i);
                end
                $finish;
            end
        endmodule"#,
    );
}
