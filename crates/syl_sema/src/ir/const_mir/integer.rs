use crate::{CompileError, TirError};
use syl_hir::MirBinaryOp;
use syl_span::Span;

// Literal arithmetic in a hardware context is checked before the final
// range check or conversion. In particular subtraction may be negative.
pub(crate) fn checked_integer_binary(
    op: MirBinaryOp,
    a: i128,
    b: i128,
    span: Span,
) -> Result<Option<i128>, CompileError> {
    use MirBinaryOp::*;
    let value = match op {
        Add => a.checked_add(b),
        Sub => a.checked_sub(b),
        Mul => a.checked_mul(b),
        Div => a.checked_div(b),
        Rem => a.checked_rem(b),
        BitAnd => Some(a & b),
        BitOr => Some(a | b),
        BitXor => Some(a ^ b),
        Shr | AShr if b >= 0 => Some(a >> b.min(127)),
        Shl => u32::try_from(b)
            .ok()
            .and_then(|shift| 1_i128.checked_shl(shift))
            .and_then(|factor| a.checked_mul(factor)),
        _ => return Ok(None),
    };
    value
        .map(Some)
        .ok_or_else(|| CompileError::lowering_at(TirError::InvalidElaborationExpression, span))
}
