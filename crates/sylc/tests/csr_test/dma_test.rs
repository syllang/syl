use super::*;
use std::path::Path;

fn dma() -> SimulationDir {
    let work = SimulationDir::new("dma-csr");
    let map = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/dma/registers.toml");
    run(
        sylc(&work)
            .arg("csr")
            .arg(map)
            .args(["--out-dir", ".", "--wiring"]),
        "generate DMA register interfaces",
    );
    work
}

#[test]
fn dma_firmware_and_reference_agree_on_every_bias_byte() {
    let work = dma();
    let reference = fs::read_to_string(work.0.join("DmaCsr.md")).unwrap();
    for row in [
        "| `transform.bias` | -128 to 127 | `SInt<8>` | `int8_t` | `i8` | `syl_dmacsr_transform_bias` |",
        "| 15:8 | `bias` | RW | `0x0000ff00` | `0x0` (0) | out `rw_transform_bias` |",
    ] {
        assert!(reference.contains(row), "missing {row}");
    }
    exercise_firmware(
        &work,
        include_str!("dma_firmware_test.rs"),
        include_str!("dma_firmware_test.c"),
    );
}

#[test]
fn dma_wiring_preserves_every_bias_byte_and_neighboring_controls() {
    let work = dma();
    fs::write(
        work.0.join("DmaRegisters.syl"),
        include_str!("dma_wiring_test.syl"),
    )
    .unwrap();
    let mut steps = vec![
        json!({
            "drive":{"rst":1, "bus_req_valid":1, "bus_rsp_ready":1, "bus_addr":0x14,
                     "bus_write":1, "bus_wdata":0x100ab, "bus_wstrb":15, "status":0},
            "clocks":["clk"], "expect":{"gain":128, "bias":0, "raw":0, "enabled":0, "sticky":0}
        }),
        json!({"drive":{"rst":0}, "clocks":["clk"], "expect":{"gain":0xab, "enabled":1}}),
    ];
    for raw in 0_u32..=255 {
        let signed = if raw < 128 { raw } else { raw | 0xff00 };
        // Strobe byte 1 only. The payload would change both gain and IRQ enable.
        steps.push(json!({
            "drive":{"bus_write":1, "bus_wstrb":2, "bus_wdata":(raw << 8) | 0x55},
            "clocks":["clk"],
            "expect":{"gain":0xab, "bias":signed, "raw":raw, "enabled":1, "bus_err":0}
        }));
        steps.push(json!({
            "drive":{"bus_write":0}, "clocks":["clk"],
            "expect":{"bus_rsp_valid":1, "bus_rdata":(raw << 8) | 0x100ab, "bus_err":0}
        }));
    }
    steps.extend([
        json!({"drive":{"bus_addr":4, "status":0x7f}, "clocks":["clk"],
               "expect":{"bus_rdata":0x71, "sticky":7}}),
        // A simultaneous hardware error survives the software W1C write.
        json!({"drive":{"bus_write":1, "bus_wdata":14, "bus_wstrb":1, "status":4},
               "clocks":["clk"], "expect":{"sticky":2}}),
        json!({"drive":{"bus_write":0, "status":0x51}, "clocks":["clk"],
               "expect":{"bus_rdata":0x55, "sticky":2}}),
        json!({"drive":{"bus_write":1, "bus_addr":0, "bus_wdata":1}, "clocks":["clk"],
               "expect":{"start":1}}),
        json!({"drive":{"bus_write":0}, "clocks":["clk"], "expect":{"start":0, "bus_rdata":0}}),
    ]);
    simulate(&work, "DmaRegisters", Value::Array(steps));
    emit(&work, "DmaRegisters");
}
