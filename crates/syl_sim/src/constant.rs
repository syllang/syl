use crate::SimError;
use syl_elab::specialization;
use syl_hw::HwExpr;

pub(crate) use specialization::Bindings;
pub(crate) type Result<T> = std::result::Result<T, SimError>;

pub(crate) fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(SimError::Invalid(message.into()))
}

pub(crate) fn eval(expr: &HwExpr, env: &Bindings) -> Result<u64> {
    specialization::eval(expr, env).map_err(SimError::Invalid)
}

pub(crate) fn dimension(source: &str, env: &Bindings) -> Result<u32> {
    specialization::dimension(source, env).map_err(SimError::Invalid)
}

pub(crate) fn number(source: &str, env: &Bindings) -> Result<u64> {
    specialization::number(source, env).map_err(SimError::Invalid)
}
