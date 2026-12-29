//! The JSON surface has no dependency on simulation state. Port names, roles
//! and widths are resolved once, before the simulator is constructed.
use crate::ParamValue;
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{Error, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer},
};
use std::{collections::BTreeMap, fmt, marker::PhantomData, ops::Deref};

impl<'de> Deserialize<'de> for super::StimulusStep {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Default, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        struct Step {
            #[serde(deserialize_with = "pins")]
            drive: BTreeMap<String, String>,
            #[serde(deserialize_with = "clocks")]
            clocks: Vec<String>,
            #[serde(deserialize_with = "pins")]
            expect: BTreeMap<String, String>,
        }
        let Object(Step {
            drive,
            clocks,
            expect,
        }) = Object::deserialize(d)?;
        Ok(Self {
            drive,
            clocks,
            expect,
        })
    }
}

// Bound an individual imported record during parsing. The complete sequence
// is charged again, including bit strings and names, before simulation.
fn pins<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    named_values(d, 64 * 1024 * 1024 / 640)
}

fn clocks<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    struct Clocks;
    impl<'de> Visitor<'de> for Clocks {
        type Value = Vec<String>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list of clock names")
        }
        fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self::Value, S::Error> {
            let mut names = Vec::new();
            while let Some(name) = seq.next_element()? {
                if names.len() >= 1024 * 1024 {
                    return Err(Error::custom("too many clocks in a replay step"));
                }
                names.push(name);
            }
            Ok(names)
        }
    }
    d.deserialize_seq(Clocks)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Document {
    pub schema_version: u32,
    pub top: String,
    #[serde(default, deserialize_with = "parameters")]
    pub params: BTreeMap<String, ParamValue>,
    #[serde(default)]
    pub seed: u64,
    #[serde(default, deserialize_with = "members")]
    pub clocks: BTreeMap<String, Object<Clock>>,
    #[serde(default, deserialize_with = "members")]
    pub resets: BTreeMap<String, Object<Reset>>,
    #[serde(default, deserialize_with = "members")]
    pub observe: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "members")]
    pub monitors: BTreeMap<String, Object<Monitor>>,
    #[serde(default, deserialize_with = "members")]
    pub scoreboards: BTreeMap<String, Object<Scoreboard>>,
    #[serde(default, deserialize_with = "members")]
    pub coverage: BTreeMap<String, Object<Coverage>>,
    pub steps: Vec<Object<Step>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Clock {
    pub period: u64,
    #[serde(default)]
    pub phase: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reset {
    pub ticks: u64,
}

#[derive(Debug, Deserialize)]
#[serde(
    untagged,
    expecting = "an unsigned integer, boolean or 01xz bit string"
)]
pub(super) enum Literal {
    Nat(u64),
    Bool(bool),
    Bits(String),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Random {
    pub min: u64,
    pub max: u64,
    #[serde(default)]
    pub hold: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Step {
    #[serde(default, deserialize_with = "members")]
    pub drive: BTreeMap<String, Literal>,
    #[serde(default, deserialize_with = "members")]
    pub random: BTreeMap<String, Object<Random>>,
    #[serde(default = "one")]
    pub repeat: u64,
    #[serde(default, deserialize_with = "present")]
    pub ticks: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    pub wait: Option<Object<Wait>>,
    #[serde(default, deserialize_with = "present")]
    pub handshake: Option<Object<Handshake>>,
    #[serde(default, deserialize_with = "members")]
    pub expect: BTreeMap<String, Literal>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Wait {
    #[serde(deserialize_with = "members")]
    pub until: BTreeMap<String, Literal>,
    pub timeout: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Handshake {
    pub clock: String,
    pub valid: String,
    pub ready: String,
    pub timeout: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Monitor {
    #[serde(default, deserialize_with = "present")]
    pub clock: Option<String>,
    #[serde(default, deserialize_with = "members")]
    pub when: BTreeMap<String, Literal>,
    #[serde(deserialize_with = "members")]
    pub expect: BTreeMap<String, Literal>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Scoreboard {
    #[serde(default, deserialize_with = "present")]
    pub clock: Option<String>,
    #[serde(default, deserialize_with = "members")]
    pub when: BTreeMap<String, Literal>,
    pub port: String,
    pub expected: Vec<Literal>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Coverage {
    #[serde(default, deserialize_with = "present")]
    pub clock: Option<String>,
    #[serde(deserialize_with = "members")]
    pub when: BTreeMap<String, Literal>,
    #[serde(default = "one")]
    pub min_hits: u64,
}

fn one() -> u64 {
    1
}

// Serde normally accepts null for an absent option, positional arrays for a
// record, and duplicate keys in maps. Those all hide test authoring errors.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Debug)]
pub(super) struct Object<T>(pub T);

impl<T> Deref for Object<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Record<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Record<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a test plan object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }
        d.deserialize_map(Record(PhantomData))
    }
}

fn members<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    named_values(d, usize::MAX)
}

fn named_values<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    d: D,
    limit: usize,
) -> Result<BTreeMap<String, T>, D::Error> {
    struct Members<T>(usize, PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Members<T> {
        type Value = BTreeMap<String, T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a mapping with unique names")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut entries = BTreeMap::new();
            while let Some(name) = map.next_key::<String>()? {
                if entries.len() >= self.0 {
                    return Err(Error::custom("too many ports in a replay step"));
                }
                if entries.contains_key(&name) {
                    return Err(Error::custom(format!("duplicate name {name:?}")));
                }
                entries.insert(name, map.next_value()?);
            }
            Ok(entries)
        }
    }
    d.deserialize_map(Members(limit, PhantomData))
}

// Keep the JSON contract local to the test protocol. The shared elaborator
// deals only in typed parameters and does not depend on a serializer.
#[derive(Serialize, Deserialize)]
#[serde(
    remote = "ParamValue",
    untagged,
    expecting = "an unsigned integer or boolean"
)]
enum Parameter {
    Nat(u64),
    Bool(bool),
}

#[derive(Serialize, Deserialize)]
struct ParameterJson(#[serde(with = "Parameter")] ParamValue);

fn parameters<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, ParamValue>, D::Error> {
    let values = members::<ParameterJson, _>(d)?;
    Ok(values.into_iter().map(|(k, v)| (k, v.0)).collect())
}

pub(super) fn serialize_parameters<S: Serializer>(
    values: &BTreeMap<String, ParamValue>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_map(
        values
            .iter()
            .map(|(name, &value)| (name, ParameterJson(value))),
    )
}
