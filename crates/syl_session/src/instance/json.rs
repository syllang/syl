//! Keep machine-readable instance files unambiguous, including when embedded
//! in another JSON record. Serde otherwise accepts arrays for named structures
//! and silently replaces duplicate keys in a map.
use super::{Bindings, ParamValue, SCHEMA_VERSION};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{Error, MapAccess, Visitor, value::MapAccessDeserializer},
};
use std::{collections::BTreeMap, fmt, marker::PhantomData};

pub(super) fn version<'de, D: Deserializer<'de>>(de: D) -> Result<u32, D::Error> {
    let version = u32::deserialize(de)?;
    if version != SCHEMA_VERSION {
        return Err(D::Error::custom(format!(
            "unsupported instance schema_version {version}, expected {SCHEMA_VERSION}"
        )));
    }
    Ok(version)
}

pub(super) fn digest<'de, D: Deserializer<'de>>(de: D) -> Result<String, D::Error> {
    let text = String::deserialize(de)?;
    if text.len() != 64 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(D::Error::custom("expected a lowercase SHA-256 digest"));
    }
    Ok(text)
}

// The v1 schema permits omitted optional keys but rejects explicit nulls.
pub(super) fn optional_digest<'de, D: Deserializer<'de>>(
    de: D,
) -> Result<Option<String>, D::Error> {
    digest(de).map(Some)
}

pub(super) fn optional_string<'de, D: Deserializer<'de>>(
    de: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(de).map(Some)
}

pub(super) fn record<'de, T: Deserialize<'de>, D: Deserializer<'de>>(de: D) -> Result<T, D::Error> {
    struct Named<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Named<T> {
        type Value = T;

        fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
            fmt.write_str("a JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }
    de.deserialize_map(Named(PhantomData))
}

pub(super) fn records<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    de: D,
) -> Result<Vec<T>, D::Error> {
    #[derive(Deserialize)]
    #[serde(transparent, bound(deserialize = "T: Deserialize<'de>"))]
    struct Named<T>(#[serde(deserialize_with = "record")] T);

    Vec::<Named<T>>::deserialize(de).map(|values| values.into_iter().map(|item| item.0).collect())
}

pub(super) fn unique_map<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    de: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    struct Unique<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Unique<T> {
        type Value = BTreeMap<String, T>;

        fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
            fmt.write_str("a JSON object with unique keys")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some(name) = map.next_key::<String>()? {
                if out.contains_key(&name) {
                    return Err(A::Error::custom(format!("duplicate instance key {name}")));
                }
                out.insert(name, map.next_value()?);
            }
            Ok(out)
        }
    }
    de.deserialize_map(Unique(PhantomData))
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Parameter {
    Natural(String),
    Bool(bool),
}

pub(crate) fn serialize_parameters<S: Serializer>(
    values: &Bindings,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_map(values.iter().map(|(name, value)| {
        let value = match value {
            ParamValue::Nat(value) => Parameter::Natural(value.to_string()),
            ParamValue::Bool(value) => Parameter::Bool(*value),
        };
        (name, value)
    }))
}

pub(super) fn parameters<'de, D: Deserializer<'de>>(de: D) -> Result<Bindings, D::Error> {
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
