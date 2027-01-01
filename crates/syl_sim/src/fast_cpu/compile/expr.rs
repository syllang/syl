use super::{B, Builder, E, HwUnaryOp, Op, Result, View, invalid, signed};
impl Builder<'_> {
    pub(super) fn assigned_expr(&mut self, e: &E, width: u32) -> Result<View> {
        let start = self.ops.len();
        let next = self.next;
        let result = self.expr(e, width)?;
        if !matches!(e, E::Select{arms,..} if arms.len()>=3) || width > 4 || result.low != 0 {
            return Ok(result);
        }
        let mut reads = Vec::new();
        crate::schedule::collect(e, self.d, &mut reads);
        let mut ids = reads.into_iter().map(|r| r.signal.0).collect::<Vec<_>>();
        ids.sort_unstable();
        ids.dedup();
        let [a, b] = ids.as_slice() else {
            return Ok(result);
        };
        let (a, b) = (self.signals[*a], self.signals[*b]);
        if let Some(table) = super::super::table::compile(
            &self.ops[start..],
            [(a.slot, a.width), (b.slot, b.width)],
            result.slot,
            width,
        ) {
            self.ops.truncate(start);
            self.next = next;
            let dst = self.alloc(width);
            self.ops.push(Op::Lookup {
                dst: dst.slot,
                a: a.slot,
                b: b.slot,
                table,
            });
            return Ok(dst);
        }
        Ok(result)
    }
    pub(super) fn resize(&mut self, v: View, w: u32, signed: bool) -> Result<View> {
        if w <= v.width {
            return Ok(v.slice(0, w));
        }
        if !signed {
            return Ok(self.snapshot(v, w));
        }
        let sign = v.slice(v.width - 1, 1);
        let fill = self.binary(B::Sub, self.zero, sign, w - v.width)?;
        let out = self.snapshot(v, w);
        self.copy(out.slice(v.width, w - v.width), fill);
        Ok(out)
    }
    // Compose a variable shift from constant slices and lane-local multiplexers.
    // A shift by the full width saturates to either zero or the replicated sign.
    fn wide_shift(&mut self, op: B, mut value: View, amount: View) -> Result<View> {
        let w = value.width;
        let stages = (32 - w.leading_zeros()).min(amount.width);
        for bit in 0..stages {
            let distance = 1u32 << bit;
            if distance == w {
                break;
            }
            let shifted = if op == B::Shl {
                let out = self.snapshot(self.zero, w);
                self.copy(
                    out.slice(distance, w - distance),
                    value.slice(0, w - distance),
                );
                out
            } else {
                self.resize(value.slice(distance, w - distance), w, op == B::AShr)?
            };
            value = self.mux(amount.slice(bit, 1), shifted, value, w)?;
        }
        let limit = self.const_word(w.into(), 32);
        let large = self.binary(B::GtEq, amount, limit, 1)?;
        let fill = if op == B::AShr {
            self.resize(value.slice(w - 1, 1), w, true)?
        } else {
            self.zero
        };
        self.mux(large, fill, value, w)
    }
    pub(super) fn expr(&mut self, e: &E, context: u32) -> Result<View> {
        self.expr_typed(e, context, signed(e))
    }
    pub(super) fn expr_typed(&mut self, e: &E, context: u32, signed_context: bool) -> Result<View> {
        match e {
            E::Resize { width, expr } => {
                // The explicit resize discards every bit above the low word.
                // Mirror unsigned Shr operand context exactly: the left
                // operand has its natural width, the distance is self-sized.
                #[cfg(feature = "fast-truncated-shr")]
                let shift = match expr.as_ref() {
                    // truncate<N> inserts an unsigned conversion. It is
                    // width-preserving here because the shift is wider than N.
                    E::Unary {
                        op: HwUnaryOp::Unsigned,
                        expr,
                    } => expr.as_ref(),
                    other => other,
                };
                #[cfg(feature = "fast-truncated-shr")]
                if *width <= 64
                    && let E::Binary {
                        op: B::Shr,
                        left,
                        right,
                    } = shift
                    && !signed(left)
                    && self.width(left)? > 64
                {
                    let bits = self.width(left)?;
                    let value = self.expr_typed(left, bits, false)?;
                    let amount = self.expr(right, 0)?;
                    let value = self.resize(value, bits, false)?;
                    let part = self.part_word(value, amount, *width)?;
                    return self.resize(part, context.max(*width), false);
                }
                let v = self.expr(expr, *width)?;
                let v = self.resize(v, *width, signed(expr))?;
                self.resize(v, context.max(*width), signed_context && signed(expr))
            }
            E::Read(t) => self.target(t),
            E::Int(x) => {
                let w = (65 - x.leading_zeros()).max(32);
                Ok(self.const_word(*x, w))
            }
            E::Bool(x) => Ok(self.const_word(u64::from(*x), 1)),
            E::HighZ | E::Zero => Ok(View::new(self.zero.slot, 1)),
            E::PartSelect { value, base, width } => {
                let a = self.expr(value, 0)?;
                let b = self.expr(base, 0)?;
                #[cfg(feature = "fast-part-select")]
                if a.width > 64 && *width <= 64 {
                    return self.part_word(a, b, *width);
                }
                let v = if a.width.max(b.width) > 64 {
                    self.wide_shift(B::Shr, a, b)?
                } else {
                    self.binary(B::Shr, a, b, a.width)?
                };
                self.resize(v, *width, false)
            }
            E::Project { value, selector } => {
                let v = self.expr(value, 0)?;
                self.select(v, selector)
            }
            E::Concat(parts) => {
                let parts = parts
                    .iter()
                    .rev()
                    .map(|p| self.expr(p, 0))
                    .collect::<Result<Vec<_>>>()?;
                let out = self.alloc(parts.iter().map(|p| p.width).sum());
                // Fully initialize all words, including unused bits in the top limb.
                for i in 0..out.width.div_ceil(64) {
                    self.ops.push(Op::Const(out.slot + i as usize, 0));
                }
                let mut bit = 0;
                for p in parts {
                    self.copy(out.slice(bit, p.width), p);
                    bit += p.width;
                }
                Ok(out)
            }
            E::MemoryRead { memory, port } => {
                let m = &self.d.memories[memory.0];
                let a = self.expr(&m.comb_reads[*port].address, 0)?;
                self.gather(memory.0, a)
            }
            E::Unary { op, expr } => {
                let v = if matches!(
                    op,
                    HwUnaryOp::Not | HwUnaryOp::Signed | HwUnaryOp::Unsigned | HwUnaryOp::BitNot
                ) {
                    self.expr(expr, 0)?
                } else {
                    self.expr_typed(expr, context, signed_context)?
                };
                match op {
                    HwUnaryOp::Signed | HwUnaryOp::Unsigned => self.resize(
                        v,
                        context.max(v.width),
                        signed_context && *op == HwUnaryOp::Signed,
                    ),
                    HwUnaryOp::BitNot => {
                        let w = if matches!(expr.as_ref(), E::Zero | E::HighZ) {
                            v.width.max(context)
                        } else {
                            v.width
                        };
                        let one = self.const_word(1, 1);
                        let ones = self.binary(B::Sub, self.zero, one, w)?;
                        self.binary(B::BitXor, v, ones, w)
                    }
                    HwUnaryOp::Not => self.binary(B::Eq, v, self.zero, 1),
                    HwUnaryOp::Neg => self.binary(B::Sub, self.zero, v, v.width.max(context)),
                    _ => Err(invalid("unsupported unary operation")),
                }
            }
            E::Binary { op, left, right } => {
                let pred = matches!(
                    op,
                    B::Lt | B::LtEq | B::Gt | B::GtEq | B::NotEq | B::Eq | B::AndAnd | B::OrOr
                );
                let natural = self
                    .width(left)?
                    .max(if matches!(op, B::Shl | B::Shr | B::AShr) {
                        0
                    } else {
                        self.width(right)?
                    });
                let ctx = if matches!(op, B::AndAnd | B::OrOr) {
                    0
                } else if pred {
                    natural
                } else {
                    context.max(natural)
                };
                if ctx > 64
                    && matches!(op, B::Lt | B::LtEq | B::Gt | B::GtEq)
                    && let (Some(x), Some(y)) = (
                        self.sign_flipped_operand(left, ctx),
                        self.sign_flipped_operand(right, ctx),
                    )
                {
                    let a = self.expr(x, 0)?;
                    let b = self.expr(y, 0)?;
                    return self.wide_order(*op, (a, b), ctx, true);
                }
                let signed_operands = if pred {
                    signed(left) && signed(right)
                } else {
                    signed_context
                };
                if *op == B::Mul && ctx > 64 {
                    let a = self.product_operand(left, ctx, signed_operands)?;
                    let b = self.product_operand(right, ctx, signed_operands)?;
                    return self.binary(*op, a, b, ctx);
                }
                let logical = matches!(op, B::AndAnd | B::OrOr);
                let a = if logical {
                    self.expr(left, 0)?
                } else {
                    self.expr_typed(left, ctx, signed_operands)?
                };
                let b = if logical || matches!(op, B::Shl | B::Shr | B::AShr) {
                    self.expr(right, 0)?
                } else {
                    self.expr_typed(right, ctx, signed_operands)?
                };
                if !matches!(
                    op,
                    B::BitAnd
                        | B::BitOr
                        | B::BitXor
                        | B::Add
                        | B::Sub
                        | B::Mul
                        | B::Div
                        | B::Rem
                        | B::Eq
                        | B::NotEq
                        | B::Lt
                        | B::LtEq
                        | B::Gt
                        | B::GtEq
                        | B::AndAnd
                        | B::OrOr
                        | B::Shl
                        | B::Shr
                        | B::AShr
                ) {
                    return Err(invalid("unsupported binary operation"));
                }
                if matches!(op, B::Shl | B::Shr | B::AShr) && ctx.max(b.width) > 64 {
                    let a = self.resize(a, ctx, *op == B::AShr)?;
                    return self.wide_shift(*op, a, b);
                }
                if *op == B::AShr
                    || signed_operands
                        && matches!(op, B::Lt | B::LtEq | B::Gt | B::GtEq | B::Div | B::Rem)
                {
                    if ctx > 64 {
                        if pred {
                            return self.wide_order(*op, (a, b), ctx, true);
                        }
                        return Err(invalid(&format!(
                            "wide signed arithmetic operand for {op:?} ({ctx} bits)"
                        )));
                    }
                    return self.signed_word_binary(*op, a, b, ctx);
                }
                let w = if pred {
                    1
                } else if matches!(op, B::Shl | B::Shr | B::AShr) {
                    a.width.max(ctx)
                } else {
                    a.width.max(b.width).max(ctx)
                };
                self.binary(*op, a, b, w)
            }
            E::Mux {
                cond,
                then_value,
                else_value,
            } => {
                let context = context
                    .max(self.width(then_value)?)
                    .max(self.width(else_value)?);
                let c = self.expr(cond, 0)?;
                let a = self.expr_typed(then_value, context, signed_context)?;
                let b = self.expr_typed(else_value, context, signed_context)?;
                self.mux(c, a, b, a.width.max(b.width).max(context))
            }
            E::Select { arms, default, .. } => {
                let context = context.max(self.width(e)?);
                let mut acc = self.expr_typed(default, context, signed_context)?;
                for (g, v) in arms.iter().rev() {
                    let c = self.expr(g, 0)?;
                    let a = self.expr_typed(v, context, signed_context)?;
                    acc = self.mux(c, a, acc, a.width.max(acc.width).max(context))?;
                }
                Ok(acc)
            }
        }
    }
    pub(super) fn width(&self, expr: &E) -> Result<u32> {
        Ok(match expr {
            E::PartSelect { width, .. } | E::Resize { width, .. } => *width,
            E::Read(t) => self.target(t)?.width,
            E::Int(n) => (65 - n.leading_zeros()).max(32),
            E::Zero
            | E::Bool(_)
            | E::HighZ
            | E::Unary {
                op: HwUnaryOp::Not, ..
            } => 1,
            E::Unary { expr, .. } => self.width(expr)?,
            E::Binary {
                op: B::Eq | B::NotEq | B::AndAnd | B::OrOr | B::Gt | B::GtEq | B::Lt | B::LtEq,
                ..
            } => 1,
            E::Binary {
                op: B::Shl | B::Shr | B::AShr,
                left,
                ..
            } => self.width(left)?,
            E::Binary { left, right, .. } => self.width(left)?.max(self.width(right)?),
            E::Mux {
                then_value,
                else_value,
                ..
            } => self.width(then_value)?.max(self.width(else_value)?),
            E::Select { arms, default, .. } => {
                let mut w = self.width(default)?;
                for (_, v) in arms {
                    w = w.max(self.width(v)?);
                }
                w
            }
            E::Concat(parts) => parts.iter().try_fold(0u32, |w, p| {
                w.checked_add(self.width(p)?)
                    .ok_or_else(|| invalid("concatenation too wide"))
            })?,
            E::Project { selector, .. } => selector.width(),
            E::MemoryRead { memory, .. } => self.d.memories[memory.0].width,
        })
    }
}
