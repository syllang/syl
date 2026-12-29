use super::{SAMPLE, parse, rejects};

fn signed(width: u32, reset: &str) -> String {
    format!(
        r#"
schema_version = 1
name = "Calibration"
address_width = 8
data_width = 64
[[registers]]
name = "data"
offset = 0
fields = [{{name = "delta", lsb = 0, width = {width}, access = "rw", signed = true, reset = {reset}}}]
"#
    )
}

#[test]
fn signed_integer_resets_and_quoted_raw_bits_cover_every_width() {
    for width in 1..=64 {
        let limit = 1_i128 << (width - 1);
        for value in [-limit, -1, 0, limit - 1] {
            let bits = value.rem_euclid(2 * limit) as u64;
            let decimal = parse(&signed(width, &value.to_string())).unwrap();
            let hex = parse(&signed(width, &format!("'0x{bits:x}'"))).unwrap();
            assert_eq!(decimal.registers[0].reset(), bits);
            assert_eq!(hex.registers[0].reset(), bits);
            assert!(
                decimal
                    .markdown()
                    .contains(&format!("`{bits:#x}` ({value})"))
            );
        }
    }
}

#[test]
fn rejects_signed_overflows_and_malformed_annotations_at_the_value() {
    for width in [1, 2, 7, 8, 16, 31, 32, 63] {
        let limit = 1_i128 << (width - 1);
        for invalid in [
            (-limit - 1).to_string(),
            limit.to_string(),
            format!("'0x{:x}'", 2 * limit),
        ] {
            let input = signed(width, &invalid);
            let error = rejects(&input, "E_CSR_RESET");
            assert_eq!(&input[error.span.start..error.span.end], invalid);
        }
    }
    for invalid in ["'true'", "1", "[]", "false, signed = true"] {
        rejects(&signed(8, "0").replace("true", invalid), "E_CSR_SCHEMA");
    }
}

#[test]
fn unsigned_maps_are_unchanged_and_signed_helpers_preserve_the_flat_cell() {
    let original = parse(SAMPLE).unwrap();
    let unsigned = parse(&SAMPLE.replace("lsb =", "signed = false, lsb =")).unwrap();
    assert_eq!(original.syl(), unsigned.syl());
    assert_eq!(original.c_header(), unsigned.c_header());
    assert_eq!(original.rust(), unsigned.rust());
    assert_eq!(original.markdown(), unsigned.markdown());

    let signed = parse(&SAMPLE.replace("reset = 3", "signed = true, reset = -1")).unwrap();
    let body = |s: String| s.split_once("cell Widget").unwrap().1.to_owned();
    assert_eq!(body(original.syl()), body(signed.syl()));
    assert!(signed.rust().starts_with(&original.rust()));
    let reference = signed.markdown();
    assert!(reference.contains(
        "| `config.mode` | -2 to 1 | `SInt<2>` | `int8_t` | `i8` | `syl_widget_config_mode` |"
    ));
    assert!(!reference.contains("syl_widget_flags"));
}
