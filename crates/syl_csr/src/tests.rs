mod signed_test;

use super::*;
use syl_span::SourceId;

const SAMPLE: &str = r#"
schema_version = 1
name = "Widget"
description = "A small controller"
address_width = 8
data_width = 32

[[registers]]
name = "flags"
offset = 12
fields = [
    { name = "active", access = "ro", lsb = 31, width = 1 },
    { name = "done", access = "w1c", lsb = 8, width = 4, reset = 5 },
]

[[registers]]
name = "config"
offset = 0
fields = [{ name = "mode", access = "rw", lsb = 1, width = 2, reset = 3 }]
"#;

fn parse(text: &str) -> Result<RegisterMap, Vec<Diagnostic>> {
    RegisterMap::parse_toml(&SourceFile::new(SourceId::new(7), "file:///map.toml", text))
}

fn rejects(text: &str, code: &str) -> Diagnostic {
    let errors = parse(text).expect_err("invalid register map accepted");
    let Some(diagnostic) = errors.iter().find(|d| d.code.as_deref() == Some(code)) else {
        panic!("wanted {code}, got {errors:?}");
    };
    assert_eq!(diagnostic.span.source, SourceId::new(7));
    assert_eq!(diagnostic.source.as_deref(), Some("syl_csr"));
    assert!(
        text.get(diagnostic.span.start..diagnostic.span.end)
            .is_some()
    );
    diagnostic.clone()
}

#[test]
fn rejects_schema_mistakes_at_every_level() {
    for (before, after) in [
        ("schema_version = 1", ""),
        ("schema_version = 1", "schema_version = '1'"),
        ("schema_version = 1", "schema_version = 1\ntyop = true"),
        ("offset = 12", "offset = 12\nsize = 1"),
        ("lsb = 31", "lsb = 31, typo = 'x'"),
        ("lsb = 31", "lsb = 31, lsb = 0"),
        ("lsb = 31", "lsb = 1.5"),
        ("width = 1", "width = true"),
        ("reset = 5", "reset = [1]"),
        ("access = \"ro\"", "kind = \"ro\""),
    ] {
        rejects(&SAMPLE.replace(before, after), "E_CSR_SCHEMA");
    }
    rejects(
        &SAMPLE.replace("version = 1", "version = 2"),
        "E_CSR_VERSION",
    );
    rejects(
        &format!(
            "{}registers = []",
            SAMPLE.split("[[registers]]").next().unwrap()
        ),
        "E_CSR_EMPTY",
    );
    rejects(
        &format!("{}fields = []", SAMPLE.split("fields =").next().unwrap()),
        "E_CSR_EMPTY",
    );
}

#[test]
fn rejects_bad_access_and_invalid_or_missing_reset_values() {
    let error = rejects(&SAMPLE.replace("\"rw\"", "\"wo\""), "E_CSR_ACCESS");
    assert_eq!(&SAMPLE[error.span.start..error.span.end], "\"rw\"");
    for (before, after) in [
        (", reset = 3", ""),
        (", reset = 5", ""),
        ("reset = 3", "reset = 4"),
        ("reset = 5", "reset = -1"),
        ("reset = 5", "reset = '0x10'"),
        ("reset = 5", "reset = '0x+5'"),
        ("reset = 5", "reset = '0x'"),
        ("reset = 5", "reset = '0x12345678901234567'"),
        ("\"rw\"", "\"ro\""),
        ("\"rw\"", "\"pulse\""),
    ] {
        rejects(&SAMPLE.replace(before, after), "E_CSR_RESET");
    }
}

#[test]
fn rejects_range_alignment_and_width_errors_without_overflow() {
    for (before, after, code) in [
        ("offset = 12", "offset = 6", "E_CSR_ALIGNMENT"),
        ("offset = 12", "offset = -4", "E_CSR_RANGE"),
        ("offset = 12", "offset = 256", "E_CSR_RANGE"),
        ("offset = 12", "offset = 9223372036854775807", "E_CSR_RANGE"),
        ("lsb = 31", "lsb = -1", "E_CSR_RANGE"),
        ("lsb = 31", "lsb = 9223372036854775807", "E_CSR_RANGE"),
        ("width = 1", "width = 2", "E_CSR_RANGE"),
        ("width = 1", "width = 0", "E_CSR_WIDTH"),
        ("width = 1", "width = -1", "E_CSR_WIDTH"),
        ("width = 1", "width = 9223372036854775807", "E_CSR_WIDTH"),
        ("data_width = 32", "data_width = 24", "E_CSR_WIDTH"),
        ("address_width = 8", "address_width = 0", "E_CSR_WIDTH"),
        ("address_width = 8", "address_width = 1", "E_CSR_WIDTH"),
        ("address_width = 8", "address_width = 33", "E_CSR_WIDTH"),
    ] {
        rejects(&SAMPLE.replace(before, after), code);
    }
}

#[test]
fn conflicts_retain_both_declarations_and_report_independent_errors() {
    let text = SAMPLE
        .replace("offset = 0", "offset = 14")
        .replace("lsb = 31", "lsb = 10");
    let errors = parse(&text).unwrap_err();
    assert_eq!(errors.len(), 3);
    assert_eq!(errors[1].code.as_deref(), Some("E_CSR_ALIGNMENT"));
    for (d, current, prior) in [(&errors[0], "8", "10"), (&errors[2], "14", "12")] {
        assert_eq!(d.code.as_deref(), Some("E_CSR_OVERLAP"));
        assert_eq!(&text[d.span.start..d.span.end], current);
        let span = d.related[0].span;
        assert_eq!(&text[span.start..span.end], prior);
    }
    rejects(
        &SAMPLE.replace("offset = 0", "offset = 12"),
        "E_CSR_OVERLAP",
    );
}

#[test]
fn rejects_unsafe_names_and_collisions_after_case_folding_and_flattening() {
    for name in [
        "",
        "module",
        "a/b",
        "../x",
        "0xff",
        "__init",
        "ABC_",
        "a__b",
        "A.abc",
        "D",
        "CON",
        "Com1",
        "Stdint",
        "Bit",
        "Reset",
        "SimpleBus",
        "資料",
        "A\\nB",
    ] {
        rejects(&SAMPLE.replace("Widget", name), "E_CSR_NAME");
    }
    for name in [
        "reg",
        "cell",
        "in",
        "fn",
        "true",
        "compile_error",
        "x*/bad",
        "1",
        "foo-bar",
    ] {
        rejects(&SAMPLE.replace("mode", name), "E_CSR_NAME");
    }
    rejects(&SAMPLE.replace("config", "FLAGS"), "E_CSR_DUPLICATE");
    rejects(&SAMPLE.replace("active", "Done"), "E_CSR_DUPLICATE");
    let clash = SAMPLE
        .replace("active", "b_c")
        .replace("config", "FLAGS_B")
        .replace("mode", "c");
    assert_eq!(rejects(&clash, "E_CSR_NAME_COLLISION").related.len(), 1);
}

#[test]
fn descriptions_are_inert_plain_text_in_the_reference_only() {
    let text = SAMPLE
        .replace(
            "A small controller",
            "*/\\n#define BAD 1\\n<script>測試</script> | [link](x) & `test`",
        )
        .replace("lsb = 31", "lsb = 31, description = 'x|y'");
    let map = parse(&text).unwrap();
    let out = map.markdown();
    assert!(out.contains("&#60;script&#62;測試&#60;&#47;script&#62;"));
    assert!(out.contains("x&#124;y"));
    for artifact in [out, map.c_header(), map.rust(), map.syl()] {
        for bad in ["<script>", "x|y", "*/\n#define BAD", "[link](x)", "`test`"] {
            assert!(!artifact.contains(bad));
        }
    }
    for bad in ["\\u0000", "\\u001B", "\\u202E", "\\u2066"] {
        rejects(
            &SAMPLE.replace("A small controller", bad),
            "E_CSR_DESCRIPTION",
        );
    }
}

#[test]
fn generated_definitions_are_sorted_and_keep_all_64_bits() {
    let map = parse(
        &SAMPLE
            .replace("data_width = 32", "data_width = 64")
            .replace("offset = 12", "offset = 16")
            .replace(
                "lsb = 1, width = 2, reset = 3",
                "lsb = 0, width = 64, reset = '0xFEDCBA9876543210'",
            ),
    )
    .unwrap();
    let constants = map.rust();
    assert_eq!(map.name(), "Widget");
    assert!(constants.find("_CONFIG_OFFSET").unwrap() < constants.find("_FLAGS_OFFSET").unwrap());
    assert!(constants.find("_DONE_MASK").unwrap() < constants.find("_ACTIVE_MASK").unwrap());
    assert!(constants.contains("SYL_WIDGET_CONFIG_MODE_MASK: u64 = 0xffffffffffffffff"));
    assert!(constants.contains("SYL_WIDGET_CONFIG_RESET: u64 = 0xfedcba9876543210"));
    assert!(
        map.c_header()
            .contains("SYL_WIDGET_FLAGS_W1C_BITS UINT64_C(0xf00)")
    );
    assert!(map.markdown().contains("0xfedcba9876543210"));
}

#[test]
fn every_access_can_fill_a_complete_word_at_each_supported_bus_width() {
    for width in [8, 16, 32, 64] {
        for (access, reset) in [
            ("ro", ""),
            ("rw", ", reset = 0xAB"),
            ("w1c", ", reset = 0x42"),
            ("pulse", ""),
        ] {
            let source = format!(
                r#"
schema_version = 1
name = "Peripheral"
address_width = 32
data_width = {width}
[[registers]]
name = "channel"
offset = 0xfffffff8
fields = [{{ name = "level", access = "{access}", lsb = 0, width = {width}{reset} }}]
"#
            );
            let cell = parse(&source).unwrap().syl();
            syl_syntax::SourceParser::new(&cell).parse_file().unwrap();
            let dir = if access == "ro" { "in" } else { "out" };
            assert!(cell.contains(&format!("{access}_channel_level: {dir} UInt<{width}>")));
            assert_eq!(cell.contains("set_channel_level"), access == "w1c");
        }
    }
}

#[test]
fn invalid_register_names_do_not_create_secondary_field_collisions() {
    for (name, code) in [
        ("FLAGS", "E_CSR_DUPLICATE"),
        ("not-portable", "E_CSR_NAME"),
        (&"L".repeat(65), "E_CSR_NAME"),
    ] {
        let source = format!(
            r#"{SAMPLE}
[[registers]]
name = "{name}"
offset = 16
fields = [
    {{ name = "active", access = "ro", lsb = 31, width = 1 }},
    {{ name = "done", access = "w1c", lsb = 8, width = 4, reset = 5 }},
]
"#
        );
        let errors = parse(&source).unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code.as_deref(), Some(code));
    }
}
