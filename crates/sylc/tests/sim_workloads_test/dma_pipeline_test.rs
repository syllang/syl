use super::super::{
    Workload, advance,
    simulation_dir::{SimulationDir, run, tool_available},
};
use super::Bench;
use std::{fs, path::Path, process::Command};

fn prove(source: &str, wrapper: &str, top: &str, sequence: &str) {
    if !tool_available("yosys") {
        eprintln!("SKIP {top}: Yosys unavailable");
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = SimulationDir::new(top);
    run(
        Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&dir.0)
            .arg("emit")
            .arg(root.join("examples/dma").join(source))
            .args(["--out", "design.sv"]),
        "emit DMA component",
    );
    fs::copy(root.join("tests/sim").join(wrapper), dir.0.join("proof.sv")).unwrap();
    run(
        Command::new("yosys").current_dir(&dir.0).args([
            "-Q",
            "-p",
            &format!(
                "read_verilog -sv design.sv proof.sv; prep -flatten -top {top};
                 check -assert; sat {sequence} -verify -prove ok 1 -show-inputs -show-outputs"
            ),
        ]),
        top,
    );
}

#[test]
fn all_descriptor_ranges_and_burst_boundaries() {
    prove("plan.syl", "dma_plan_test.sv", "DmaPlanTest", "");
}

#[test]
fn all_four_pixel_lanes_gain_and_bias_values_in_two_stages() {
    prove("adjust.syl", "dma_pixel_test.sv", "DmaPixelTest", "-seq 4");
}

pub(super) fn adjust(pixel: u8, gain: u8, bias: i8) -> u8 {
    let rounded = (i32::from(pixel) * i32::from(gain) + 64) / 128;
    (rounded + i32::from(bias)).clamp(0, 255) as u8
}

#[test]
fn pixels_keep_their_signed_offsets_and_masks_across_stalls() {
    let workload = Workload::example("dma/adjust.syl", "AdjustPixels");
    let mut dut = Bench::new(&workload);
    let mut rng = 0xda79_5a83;
    let mut sent = 0;
    let mut received = 0;
    let mut stalled = 0;
    let mut pending = None;
    let mut products = None;
    let mut result = None;
    for cycle in 0..520 {
        let random = advance(&mut rng);
        let ready = cycle >= 512 || (cycle % 31 >= 8 && random & 1 != 0);
        if pending.is_none() && cycle < 500 && random & 6 != 0 {
            // Include exact half steps, extreme signed values and saturation.
            let (word, gain, bias) = match sent {
                0 => (0xff80_0100u32, 64u8, -128i8),
                1 => (0xffff_0100, 255, 127),
                2 => (0xff03_0100, 64, 0),
                _ => (
                    advance(&mut rng),
                    (random >> 16) as u8,
                    (random >> 24) as i8,
                ),
            };
            let tag = (random >> 5) & 31;
            pending = Some((word, gain, bias, tag));
        }
        let (word, gain, bias, tag) = pending.unwrap_or_default();
        dut.set(&[
            ("up_valid", u64::from(pending.is_some())),
            ("up_payload", (u64::from(word) << 5) | u64::from(tag)),
            ("gain", u64::from(gain)),
            ("bias", u64::from(bias as u8)),
            ("down_ready", u64::from(ready)),
        ]);
        let advance_output = result.is_none() || ready;
        let accept = products.is_none() || advance_output;
        dut.expect(&[
            ("up_ready", u64::from(accept)),
            ("down_valid", u64::from(result.is_some())),
        ]);
        if let Some(expected) = result {
            dut.expect(&[("down_payload", expected)]);
            if ready {
                received += 1;
            } else {
                stalled += 1;
            }
        }
        if advance_output {
            result = products.take();
        }
        if accept && pending.take().is_some() {
            let pixels = word.to_le_bytes().map(|p| adjust(p, gain, bias));
            products = Some((u64::from(u32::from_le_bytes(pixels)) << 5) | u64::from(tag));
            sent += 1;
        }
        dut.step(&[]);
    }
    assert_eq!(sent, received);
    assert!(sent > 120 && stalled > 80, "sent={sent} stalled={stalled}");
    dut.replay();
}
