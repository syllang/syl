#include "DmaCsr.h"
#include <assert.h>

int main(void) {
    assert(SYL_DMACSR_TRANSFORM_OFFSET == 0x14);
    assert(SYL_DMACSR_TRANSFORM_BIAS_MASK == 0xff00);
    for (int bias = -128; bias <= 127; ++bias) {
        uint32_t field = ((uint32_t)bias & 255u) << 8;
        assert(syl_dmacsr_transform_bias_encode((int8_t)bias) == field);
        assert(syl_dmacsr_transform_bias_decode(field | UINT32_C(0xffff00ff)) == bias);
    }
    return 0;
}
