use super::{B, Builder, E, HwUnaryOp, Op, Result, View};

impl Builder<'_> {
    // A zero extension can be implicit in the number of limbs. Keep the
    // inner unsigned cast self-sized, even if it contains another product.
    pub(super) fn product_operand(&mut self, e: &E, ctx: u32, signed: bool) -> Result<View> {
        if let E::Unary {
            op: HwUnaryOp::Unsigned,
            expr,
        } = e
            && let E::Resize { width, expr } = expr.as_ref()
            && let E::Unary {
                op: HwUnaryOp::Unsigned,
                expr,
            } = expr.as_ref()
        {
            let v = self.expr(expr, 0)?;
            return Ok(v.slice(0, v.width.min(*width)));
        }
        self.expr_typed(e, ctx, signed)
    }

    fn words(&mut self, v: View) -> Result<Vec<View>> {
        (0..v.width)
            .step_by(64)
            .map(|low| {
                let slot = self.word(v.limb(low, 64, self.zero))?;
                Ok(View::new(slot, 64))
            })
            .collect()
    }

    // Row-wise schoolbook multiplication modulo 2^width. Signed operands
    // already have their two's-complement bit pattern at the result width.
    pub(super) fn product(&mut self, a: View, b: View, width: u32) -> Result<View> {
        let a = self.words(a)?;
        let b = self.words(b)?;
        let n = width.div_ceil(64) as usize;
        let mut digits = vec![self.zero; n];
        for (i, &x) in a.iter().take(n).enumerate() {
            let mut carry = self.zero;
            for (j, &y) in b.iter().take(n - i).enumerate() {
                let k = i + j;
                let mut low = self.binary(B::Mul, x, y, 64)?;
                let mut high = self.zero;
                if k + 1 < n {
                    high = self.alloc(64);
                    self.ops.push(Op::MulHigh {
                        dst: high.slot,
                        a: x.slot,
                        b: y.slot,
                    });
                }
                // x*y + old + carry <= 2^128 - 1. Each addition to the
                // low word can wrap independently, so count both carries.
                for term in [digits[k], carry] {
                    if term.slot == self.zero.slot {
                        continue;
                    }
                    let sum = self.binary(B::Add, low, term, 64)?;
                    if k + 1 < n {
                        let overflow = self.binary(B::Lt, sum, low, 1)?;
                        high = self.binary(B::Add, high, overflow, 64)?;
                    }
                    low = sum;
                }
                digits[k] = low;
                carry = high;
            }
            if i + b.len() < n {
                digits[i + b.len()] = carry;
            }
        }
        let out = self.alloc(width);
        for (i, digit) in digits.into_iter().enumerate() {
            let low = i as u32 * 64;
            self.copy(out.slice(low, (width - low).min(64)), digit);
        }
        Ok(out)
    }
}
