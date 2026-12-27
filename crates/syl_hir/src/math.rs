//! Natural-number intrinsics shared by constant folding and elaboration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NatBuiltin {
    Clog2,
    Min,
    Max,
    Pow2,
    IsPow2,
}
impl NatBuiltin {
    pub fn resolve(name: &str) -> Option<Self> {
        Some(match name {
            "clog2" => Self::Clog2,
            "min" => Self::Min,
            "max" => Self::Max,
            "pow2" => Self::Pow2,
            "is_pow2" => Self::IsPow2,
            _ => return None,
        })
    }
    pub fn arity(self) -> usize {
        if matches!(self, Self::Min | Self::Max) {
            2
        } else {
            1
        }
    }
    /// The predicate returns zero or one. Overflow and wrong arity return None.
    pub fn evaluate(self, args: &[u64]) -> Option<u64> {
        match (self, args) {
            (Self::Clog2, [n]) => Some(u64::from(64 - n.saturating_sub(1).leading_zeros())),
            (Self::Min, [a, b]) => Some(*a.min(b)),
            (Self::Max, [a, b]) => Some(*a.max(b)),
            (Self::Pow2, [n]) => 1u64.checked_shl((*n).try_into().ok()?),
            (Self::IsPow2, [n]) => Some(n.is_power_of_two().into()),
            _ => None,
        }
    }
}
pub fn is_bit_builtin(name: &str) -> bool {
    matches!(
        name,
        "UInt"
            | "SInt"
            | "Bits"
            | "zext"
            | "sext"
            | "resize"
            | "truncate"
            | "as_uint"
            | "as_sint"
            | "as_bits"
            | "pack"
            | "unpack"
            | "bits_of"
            | "$part_select"
            | "mem_read_comb"
    )
}
