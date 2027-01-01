//! Independent checks through the public two-state execution API.
#[path = "../examples/fixtures/compile_test.rs"]
mod source;

use num_bigint::BigUint;
use syl_sim::{JitStepper, SimDesign};

fn lower(src: &str) -> SimDesign {
    SimDesign::lower(
        &source::compile(&[("test", src)]),
        "Top",
        &Default::default(),
    )
    .unwrap()
}

#[test]
fn request_response_is_recomputed_and_only_the_final_drive_reaches_the_edge() {
    let d = lower(
        r#"
cell Top<D:Domain>(clk:in Clock<D>,rst:in Reset<D>,resp:in UInt<8>,
                   req:out UInt<8>,state:out UInt<8>) {
    reg q:UInt<8> reset(rst,0)
    next q := resp
    req := q + resp
    state := q
    assert(not (resp eq 7))
    assert(not (resp eq 9))
}"#,
    );
    let mut continuous = JitStepper::new(&d).unwrap();
    let req = continuous.port("req").unwrap();
    let resp = continuous.port("resp").unwrap();
    let q = continuous.port("state").unwrap();
    let mut split = JitStepper::with_requests(&d, &[req]).unwrap();
    let stream = [0u64, 0x1ff, 1, 7, 9, 0, 9];
    for (s, cuts, reduced) in [
        (&mut continuous, &[7][..], false),
        (&mut split, &[1, 3, 4, 4, 7][..], true),
    ] {
        for _ in 0..2 {
            s.restart();
            assert_eq!(s.cycle(), 0);
            assert_eq!(s.failure(), None);
            let mut last = 0;
            for &end in cuts {
                while s.cycle() < end {
                    let i = s.cycle() as usize;
                    let input = stream[i];
                    assert!(s.read(q).is_err());
                    assert!(s.commit().is_err());
                    s.drive(resp, 9).unwrap(); // transient would fail the second assertion
                    s.settle_requests();
                    assert_eq!(s.read(req).unwrap(), (last + 9) & 255);
                    if reduced {
                        assert!(s.read(q).is_err());
                        assert!(s.commit().is_err());
                    }
                    s.drive(resp, input).unwrap();
                    assert!(s.read(req).is_err());
                    for _ in 0..2 {
                        s.settle();
                        assert_eq!(s.read(q).unwrap(), last);
                        assert_eq!(s.read(req).unwrap(), (last + input) & 255);
                    }
                    s.commit().unwrap();
                    assert_eq!(s.cycle(), i as u64 + 1);
                    assert_eq!(s.failure().map(|x| x.0), (i >= 3).then_some(4));
                    last = input & 255;
                }
            }
        }
    }
    assert_eq!(continuous.failure(), split.failure());
    let first = split.failure().unwrap().1;
    split.restart();
    split.drive(resp, 9).unwrap();
    split.settle();
    split.commit().unwrap();
    assert_ne!(first, split.failure().unwrap().1);
}

#[test]
fn high_product_with_sign_extension_truncation_and_carries() {
    let d = lower(
        r#"
cell Top<D:Domain>(clk:in Clock<D>,rst:in Reset<D>,a:in UInt<64>,b:in UInt<64>,
                   x:in UInt<193>,y:in UInt<193>,
                   lo:out UInt<64>,uu:out UInt<64>,ss:out UInt<64>,su:out UInt<64>,
                   wide:out UInt<193>,cut:out UInt<64>,stored:out UInt<64>) {
    signal unsigned_p:UInt<128> := zext<128>(a) * zext<128>(b)
    signal signed_p:UInt<128> := sext<128>(a) * sext<128>(b)
    signal mixed_p:UInt<128> := sext<128>(a) * zext<128>(b)
    signal p:UInt<193> := x * y
    reg q:UInt<64> reset(rst,0)
    next q := p[128:65]
    lo := unsigned_p[63:0]
    uu := unsigned_p[127:64]
    ss := signed_p[127:64]
    su := mixed_p[127:64]
    wide := p
    cut := p[128:65]
    stored := q
}"#,
    );
    let mut s = JitStepper::new(&d).unwrap();
    let [a, b, x, y, lo, uu, ss, su, wide, cut, stored] = [
        "a", "b", "x", "y", "lo", "uu", "ss", "su", "wide", "cut", "stored",
    ]
    .map(|n| s.port(n).unwrap());
    let mut seed = 0xd7e0_593b_5c43_3487u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let cases = [0, 1, 1 << 63, (1 << 63) - 1, u64::MAX, u64::MAX - 1];
    let mut previous = 0;
    for i in 0..1024 {
        let lhs = cases.get(i / 6).copied().unwrap_or_else(&mut random);
        let rhs = if i < 36 { cases[i % 6] } else { random() };
        s.drive(a, lhs).unwrap();
        s.drive(b, rhs).unwrap();
        let mut product = BigUint::from(1u8);
        for (id, v) in [(x, lhs), (y, rhs)] {
            let mut operand = BigUint::default();
            for limb in 0..4 {
                let word = if i < 36 || limb == 0 { v } else { random() };
                s.drive_word(id, limb, word).unwrap();
                operand += BigUint::from(if limb == 3 { word & 1 } else { word }) << (limb * 64);
            }
            product *= operand;
        }
        s.settle();
        let unsigned = (lhs as u128) * (rhs as u128);
        let signed = (lhs as i64 as i128) * (rhs as i64 as i128);
        let mixed = (lhs as i64 as i128) * (rhs as i128);
        assert_eq!(s.read(lo).unwrap(), unsigned as u64);
        assert_eq!(s.read(uu).unwrap(), (unsigned >> 64) as u64);
        assert_eq!(s.read(ss).unwrap(), (signed >> 64) as u64);
        assert_eq!(s.read(su).unwrap(), (mixed >> 64) as u64);
        let mut digits = product.to_u64_digits();
        digits.resize(4, 0);
        digits[3] &= 1;
        for (limb, v) in digits.into_iter().enumerate() {
            assert_eq!(s.read_word(wide, limb).unwrap(), v);
        }
        assert_eq!(s.read(stored).unwrap(), previous);
        previous = (&product >> 65usize)
            .to_u64_digits()
            .first()
            .copied()
            .unwrap_or_default();
        assert_eq!(s.read(cut).unwrap(), previous);
        s.commit().unwrap();
    }
}
