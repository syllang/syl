//! Strict port maps shared by stimulus files and simulation model replies.
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor},
};
use std::{collections::BTreeMap, fmt, marker::PhantomData};

// A repeated port must never silently replace a drive or an expectation.
pub(super) struct PortMap<T>(pub BTreeMap<String, T>);

impl<T> Default for PortMap<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for PortMap<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PortVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for PortVisitor<T> {
            type Value = PortMap<T>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object of port values")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut ports = BTreeMap::new();
                while let Some((name, value)) = map.next_entry::<String, T>()? {
                    if ports.insert(name.clone(), value).is_some() {
                        return Err(de::Error::custom(format!("duplicate port {name}")));
                    }
                }
                Ok(PortMap(ports))
            }
        }
        deserializer.deserialize_map(PortVisitor(PhantomData))
    }
}
