include!("TimerCsr.rs");
include!("Wide.rs");

fn main() {
    let reset: u32 = SYL_TIMERCSR_CONTROL_RESET;
    let event_mask: u32 = SYL_TIMERCSR_STATUS_EVENTS_MASK;
    assert_eq!(reset & SYL_TIMERCSR_CONTROL_RW_BITS, 0x1230);
    assert_eq!(SYL_TIMERCSR_CONTROL_DIVIDER_WIDTH, 12);
    assert_eq!(SYL_TIMERCSR_CONTROL_RELOAD_MASK, 1 << 31);
    assert_eq!(SYL_TIMERCSR_COUNT_VALUE_MASK, u32::MAX);
    assert_eq!(SYL_TIMERCSR_STATUS_OFFSET, 4);
    assert_eq!(SYL_TIMERCSR_COUNT_OFFSET, 8);
    assert_eq!(SYL_TIMERCSR_STATUS_RO_BITS, 1);
    assert_eq!(SYL_TIMERCSR_STATUS_W1C_BITS, event_mask);
    assert_eq!((5 << SYL_TIMERCSR_STATUS_EVENTS_SHIFT) & event_mask, 0x280);
    assert_eq!(SYL_WIDE_DATA_OFFSET, 0xffff_fff8u32);
    assert_eq!(SYL_WIDE_DATA_VALUE_MASK, u64::MAX);
    assert_eq!(SYL_WIDE_DATA_RESET, 0xfedc_ba98_7654_3210u64);
}
