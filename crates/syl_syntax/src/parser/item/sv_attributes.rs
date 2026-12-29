//! Portable synthesis attribute spelling for the SystemVerilog backend.

pub(super) fn valid_key(key: &str) -> bool {
    !key.contains('$') && syl_sv_names::is_simple_identifier(key)
}

pub(super) fn valid_value(value: &str) -> bool {
    !value.contains("*)") && !value.contains("(*") && !value.chars().any(char::is_control)
}
