//! Serde adapter for effective hardware bindings in instance descriptions,
//! interface reports and source maps. Use `#[serde(with = "syl_session::instance::parameters")]`
//! on a field of type [Bindings].
use super::{Bindings, ParamValue, json::unique_map};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Parameter {
    Natural(String),
    Bool(bool),
}

/// Write natural values as exact decimal strings and booleans as JSON booleans.
pub fn serialize<S: Serializer>(values: &Bindings, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_map(values.iter().map(|(name, value)| {
        let value = match value {
            ParamValue::Nat(value) => Parameter::Natural(value.to_string()),
            ParamValue::Bool(value) => Parameter::Bool(*value),
        };
        (name, value)
    }))
}

/// Read an object with unique keys and canonical unsigned 64-bit decimals.
pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Bindings, D::Error> {
    unique_map(de)?
        .into_iter()
        .map(|(name, value)| {
            let value = match value {
                Parameter::Natural(text) => {
                    let value = text
                        .parse::<u64>()
                        .ok()
                        .filter(|n| n.to_string() == text)
                        .ok_or_else(|| D::Error::custom(format!("invalid natural for {name}")))?;
                    ParamValue::Nat(value)
                }
                Parameter::Bool(value) => ParamValue::Bool(value),
            };
            Ok((name, value))
        })
        .collect()
}
