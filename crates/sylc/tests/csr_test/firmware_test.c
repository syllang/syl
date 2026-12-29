#include "TimerCsr.h"
#include "TimerCsr.h"
#include "Wide.h"

_Static_assert(SYL_TIMERCSR_ADDRESS_WIDTH == 8, "address width");
_Static_assert(SYL_TIMERCSR_DATA_WIDTH == 32, "word width");
_Static_assert(SYL_TIMERCSR_CONTROL_OFFSET == 0, "control byte offset");
_Static_assert(SYL_TIMERCSR_STATUS_OFFSET == 4, "status byte offset");
_Static_assert(SYL_TIMERCSR_COUNT_OFFSET == 8, "count byte offset");
_Static_assert(SYL_TIMERCSR_COUNT_RO_BITS == UINT32_MAX, "live counter");
_Static_assert(SYL_TIMERCSR_CONTROL_RW_BITS == 0xfff1, "stored controls");
_Static_assert(SYL_TIMERCSR_CONTROL_PULSE_BITS == (UINT32_C(1) << 31), "reload");
_Static_assert(SYL_TIMERCSR_STATUS_W1C_BITS == 0x380, "sticky events");
_Static_assert(SYL_WIDE_DATA_OFFSET == UINT32_C(0xfffffff8), "last byte offset");
_Static_assert(SYL_WIDE_DATA_RESET == UINT64_C(0xfedcba9876543210), "wide reset");
_Static_assert(SYL_WIDE_DATA_VALUE_MASK == UINT64_MAX, "wide mask");

int main(void) {
    const uint32_t mask = SYL_TIMERCSR_CONTROL_DIVIDER_MASK;
    const uint32_t shift = SYL_TIMERCSR_CONTROL_DIVIDER_SHIFT;
    const uint32_t initial = (SYL_TIMERCSR_CONTROL_RESET & mask) >> shift;
    const uint32_t control = SYL_TIMERCSR_CONTROL_ENABLE_MASK | ((0xabcU << shift) & mask);
    return initial != 0x123U || control != 0xabc1U;
}
