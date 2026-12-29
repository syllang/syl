include!("Trim.rs");

const DELTA: i16 = syl_trim_config_delta_decode(SYL_TRIM_CONFIG_RESET);
const MIN: u64 = syl_trim_wide_value_encode(i64::MIN);

fn main() {
    assert_eq!(syl_trim_config_flag_encode(-1), 1);
    assert_eq!(syl_trim_config_flag_decode(1), -1);
    assert_eq!(syl_trim_config_flag_decode(2), 0);
    assert_eq!(syl_trim_config_events_decode(SYL_TRIM_CONFIG_RESET), -1);
    assert_eq!(syl_trim_config_events_encode(-4), 1 << 24);
    assert_eq!(syl_trim_config_events_encode(7), 7 << 22);

    assert_eq!(DELTA, -256);
    for i in -256i16..=255 {
        let bits = ((i as u64) & 511) << 7;
        assert_eq!(syl_trim_config_delta_encode(i), bits);
        assert_eq!(syl_trim_config_delta_decode(bits | !0xff80), i);
    }

    assert_eq!(syl_trim_config_trigger_encode(-(1 << 30)), 1 << 63);
    assert_eq!(syl_trim_config_trigger_decode(1 << 63), -(1 << 30));
    assert_eq!(syl_trim_config_trigger_decode(u64::MAX >> 1), (1 << 30) - 1);
    assert_eq!(syl_trim_wide_value_decode(SYL_TRIM_WIDE_RESET), i64::MIN);
    assert_eq!(MIN, 1 << 63);
    assert_eq!(syl_trim_wide_value_decode(u64::MAX), -1);
    assert_eq!(syl_trim_wide_value_decode(u64::MAX >> 1), i64::MAX);
}
