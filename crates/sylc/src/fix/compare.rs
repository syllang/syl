//! Parse against the newly derived shape. This accepts reordered keys and
//! escaped Unicode but rejects duplicate keys at every level. The caller
//! never deserializes an externally supplied edit into a trusted value.
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, Error, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;
use std::{collections::BTreeSet, fmt};

pub(super) fn matches(expected: &Value, input: &[u8]) -> bool {
    let mut reader = serde_json::Deserializer::from_slice(input);
    Expected(expected).deserialize(&mut reader).is_ok() && reader.end().is_ok()
}

struct Expected<'a>(&'a Value);

impl<'de> DeserializeSeed<'de> for Expected<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, input: D) -> Result<(), D::Error> {
        match self.0 {
            Value::Object(_) => input.deserialize_map(self),
            Value::Array(_) => input.deserialize_seq(self),
            value if Value::deserialize(input)? == *value => Ok(()),
            _ => Err(D::Error::custom("different value")),
        }
    }
}

impl<'de> Visitor<'de> for Expected<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the original candidate report")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut seen = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            let expected = self
                .0
                .get(&key)
                .ok_or_else(|| A::Error::custom("unknown field"))?;
            if !seen.insert(key) {
                return Err(A::Error::custom("duplicate field"));
            }
            map.next_value_seed(Expected(expected))?;
        }
        if self.0.as_object().is_none_or(|m| m.len() != seen.len()) {
            return Err(A::Error::custom("missing field"));
        }
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let values = self
            .0
            .as_array()
            .ok_or_else(|| A::Error::custom("unexpected list"))?;
        for value in values {
            seq.next_element_seed(Expected(value))?
                .ok_or_else(|| A::Error::custom("missing item"))?;
        }
        if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
            return Err(A::Error::custom("extra item"));
        }
        Ok(())
    }
}
