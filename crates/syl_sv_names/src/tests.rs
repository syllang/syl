use super::*;

#[test]
fn vocabulary_is_ordered_unique_and_case_sensitive() {
    assert!(KEYWORDS.windows(2).all(|pair| pair[0] < pair[1]));
    for name in KEYWORDS {
        assert!(is_reserved(name));
        assert!(!is_simple_identifier(name));
        assert!(is_simple_identifier(&name.to_uppercase()));
    }
    for name in ["always_ff", "input", "output", "wire", "endmodule", "xor"] {
        assert!(is_reserved(name));
    }
}

#[test]
fn distinguishes_raw_identifiers_from_system_names_and_escaped_tokens() {
    for name in ["_", "Ready", "a_01", "lane$2", "syl$index0", "input_data"] {
        assert!(is_simple_identifier(name));
    }
    for name in [
        "", "0", "1x", "$display", "a b", "x.y", "x\n", "é", r"\wire ",
    ] {
        assert!(!is_simple_identifier(name));
    }
}
