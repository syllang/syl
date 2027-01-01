#[path = "../../examples/fixtures/compile_test.rs"]
mod source;
use crate::{FastProgram, HwBinaryOp, SimDesign, fast_cpu::kernel::FastOp, jit_cpu::liveness};

#[test]
fn zero_extended_product_only_keeps_the_observed_halves() {
    let source = "cell Product(a: in UInt<64>, b: in UInt<64>) -> q: UInt<128> {
        q := zext<128>(a) * zext<128>(b)
    }";
    let ir = source::compile(&[("product", source)]);
    let d = SimDesign::lower(&ir, "Product", &Default::default()).unwrap();
    let p = FastProgram::new(&d).unwrap();
    let q = d.top_ports().iter().find(|port| port.name == "q").unwrap();
    let (dst, _) = p.signals[q.signal.0];
    for (low, high) in [(1, 1), (1, 0), (0, 1)] {
        let mut live = vec![0; p.slots];
        if low == 1 {
            live[dst] = u64::MAX;
        }
        if high == 1 {
            live[dst + 1] = u64::MAX;
        }
        let ops = liveness::trace(p.comb.iter(), &mut live);
        let halves = ops.iter().fold((0, 0), |(lo, hi), op| match op {
            FastOp::Binary {
                op: HwBinaryOp::Mul,
                ..
            } => (lo + 1, hi),
            FastOp::MulHigh { .. } => (lo, hi + 1),
            _ => (lo, hi),
        });
        assert_eq!(halves, (low, high), "{ops:?}");
    }
}
