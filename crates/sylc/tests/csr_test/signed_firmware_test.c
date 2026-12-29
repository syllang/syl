#include "Trim.h"
#include <assert.h>

int main(void) {
    assert(syl_trim_config_flag_encode(-1) == 1);
    assert(syl_trim_config_flag_decode(1) == -1);
    assert(syl_trim_config_flag_decode(2) == 0);
    assert(syl_trim_config_events_decode(SYL_TRIM_CONFIG_RESET) == -1);
    assert(syl_trim_config_events_encode(-4) == UINT64_C(0x1000000));
    assert(syl_trim_config_events_encode(7) == UINT64_C(0x1c00000));

    assert(syl_trim_config_delta_decode(SYL_TRIM_CONFIG_RESET) == -256);
    for (int i = -256; i <= 255; ++i) {
        uint64_t bits = ((uint64_t)i & 511u) << 7;
        assert(syl_trim_config_delta_encode((int16_t)i) == bits);
        assert(syl_trim_config_delta_decode(bits | ~UINT64_C(0xff80)) == i);
    }

    assert(syl_trim_config_trigger_encode(-1073741824) == (UINT64_C(1) << 63));
    assert(syl_trim_config_trigger_decode(UINT64_C(1) << 63) == -1073741824);
    assert(syl_trim_config_trigger_decode(UINT64_MAX >> 1) == 1073741823);
    assert(syl_trim_wide_value_decode(SYL_TRIM_WIDE_RESET) == INT64_MIN);
    assert(syl_trim_wide_value_encode(INT64_MIN) == (UINT64_C(1) << 63));
    assert(syl_trim_wide_value_decode(UINT64_MAX) == -1);
    assert(syl_trim_wide_value_decode(UINT64_MAX >> 1) == INT64_MAX);
    return 0;
}
