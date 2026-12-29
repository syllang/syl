//! Shared specialization of elaborated hardware. Input expressions and
//! dimensions come from HWIR. Only source-level defaults count as bindings,
//! never a placeholder used to print a standalone module.
mod constant;
mod path;

pub use constant::{dimension, eval, number};
pub use path::{Generate, SourceName, qualify_local_paths};
use std::collections::BTreeMap;
use syl_hw::{HwInstance, ParametricHwModule};

/// Concrete value of a generic hardware parameter.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum ParamValue {
    Nat(u64),
    Bool(bool),
}

/// Parameters in a module or generated scope, ordered by name.
pub type Bindings = BTreeMap<String, ParamValue>;
type Result<T> = std::result::Result<T, String>;

fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(message.into())
}

/// Check explicit choices, then evaluate dependent defaults in declaration order.
pub fn bindings(module: &ParametricHwModule, overrides: &Bindings) -> Result<Bindings> {
    let mut out = Bindings::new();
    for p in module.params() {
        let value = if let Some(value) = overrides.get(p.name()) {
            if p.is_string() || matches!(value, ParamValue::Bool(_)) != p.is_bool() {
                return invalid(format!(
                    "wrong parameter type for {}.{}",
                    module.name(),
                    p.name()
                ));
            }
            *value
        } else {
            let default = p
                .default_expr()
                .ok_or_else(|| format!("missing parameter {}.{}", module.name(), p.name()))?;
            typed(eval(default, &out)?, p.is_bool())?
        };
        out.insert(p.name().into(), value);
    }
    if let Some(key) = overrides.keys().find(|k| !out.contains_key(*k)) {
        return invalid(format!("unknown parameter {}.{key}", module.name()));
    }
    Ok(out)
}

fn typed(value: u64, boolean: bool) -> Result<ParamValue> {
    if boolean {
        if value > 1 {
            return invalid(format!("invalid boolean value {value}"));
        }
        Ok(ParamValue::Bool(value != 0))
    } else {
        Ok(ParamValue::Nat(value))
    }
}

/// Evaluate an instance's explicit bindings in the parent scope.
pub fn instance_parameters(
    module: &ParametricHwModule,
    instance: &HwInstance,
    parent: &Bindings,
    path: &str,
) -> Result<Bindings> {
    let mut params = Bindings::new();
    for bind in instance.params() {
        let formal = module
            .params()
            .iter()
            .find(|p| p.name() == bind.name())
            .ok_or_else(|| format!("unknown parameter {path}.{}", bind.name()))?;
        if formal.is_string() {
            return invalid(format!(
                "cannot bind string parameter {path}.{}",
                bind.name()
            ));
        }
        params.insert(
            bind.name().into(),
            typed(number(bind.value(), parent)?, formal.is_bool())?,
        );
    }

    Ok(params)
}

#[cfg(test)]
mod tests;
