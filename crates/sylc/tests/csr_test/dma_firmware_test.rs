include!("DmaCsr.rs");

fn main() {
    assert_eq!(SYL_DMACSR_TRANSFORM_OFFSET, 0x14);
    assert_eq!(SYL_DMACSR_TRANSFORM_BIAS_MASK, 0xff00);
    for bias in i8::MIN..=i8::MAX {
        let field = u32::from(bias.to_ne_bytes()[0]) << 8;
        assert_eq!(syl_dmacsr_transform_bias_encode(bias), field);
        assert_eq!(syl_dmacsr_transform_bias_decode(field | 0xffff00ff), bias);
    }
}
