use super::*;

fn trim() -> SimulationDir {
    let work = SimulationDir::new("csr-signed");
    fs::write(work.0.join("map.toml"), include_str!("signed_test.toml")).unwrap();
    run(
        sylc(&work).args(["csr", "map.toml", "--out-dir", "."]),
        "generate signed register interfaces",
    );
    work
}

#[test]
fn signed_codecs_handle_partial_words_sign_bits_and_64_bit_extremes() {
    let work = trim();
    exercise_firmware(
        &work,
        include_str!("signed_firmware_test.rs"),
        include_str!("signed_firmware_test.c"),
    );
}

#[test]
fn signed_syl_maps_preserve_raw_bits_and_sign_extend_every_pattern() {
    let work = trim();
    fs::write(
        work.0.join("SignedPorts.syl"),
        include_str!("signed_ports_test.syl"),
    )
    .unwrap();
    let steps = (0_u64..512)
        .map(|raw| {
            let wide = (raw << 55) | raw;
            let signed = if raw < 256 { raw } else { raw | 0xfe00 };
            json!({
                "drive": {"raw":raw, "wide":wide},
                "expect": {"narrow":raw, "extended":signed, "flag":raw & 1,
                           "mask":(raw & 1) * 255, "copy":wide}
            })
        })
        .collect();
    simulate(&work, "SignedPorts", Value::Array(steps));
    emit(&work, "SignedPorts");
    if tool_available("verilator") {
        run(
            Command::new("verilator").current_dir(&work.0).args([
                "--lint-only",
                "--sv",
                "--top-module",
                "SignedPorts",
                "SignedPorts.sv",
            ]),
            "lint signed conversion maps",
        );
    }
}
