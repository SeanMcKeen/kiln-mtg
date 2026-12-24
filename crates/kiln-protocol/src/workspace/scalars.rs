//! Exact scalar encodings for JavaScript clients. Legacy artifacts keep
//! their existing numeric encodings; workspace DTOs use these types.

use std::{borrow::Cow, fmt};

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// An exact unsigned integer encoded as canonical decimal text on the wire.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct U64(pub u64);

impl fmt::Display for U64 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl From<u64> for U64 {
    fn from(value: u64) -> Self {
        Self(value)
    }
}

impl Serialize for U64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for U64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let value: u64 = text.parse().map_err(de::Error::custom)?;
        if text != value.to_string() {
            return Err(de::Error::custom(
                "expected canonical unsigned decimal text",
            ));
        }
        Ok(Self(value))
    }
}

impl JsonSchema for U64 {
    fn schema_name() -> Cow<'static, str> {
        "U64".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        // Accept 1–19 digit values directly; the 20-digit alternatives
        // constrain each prefix against u64::MAX instead of only its length.
        let max = u64::MAX.to_string();
        let mut alternatives = vec!["0".to_owned(), "[1-9][0-9]{0,18}".to_owned(), max.clone()];
        for (i, digit) in max.bytes().enumerate() {
            let low = if i == 0 { b'1' } else { b'0' };
            if digit > low {
                alternatives.push(format!(
                    "{}[{}-{}][0-9]{{{}}}",
                    &max[..i],
                    char::from(low),
                    char::from(digit - 1),
                    max.len() - i - 1
                ));
            }
        }
        json_schema!({
            "type": "string", "pattern": format!("^({})$", alternatives.join("|")),
            "description": "Canonical decimal u64 (0 through 18446744073709551615); never parse as a JavaScript Number.",
            "maxLength": 20
        })
    }
}

/// Opaque UUID identity. Constructors reject nil and noncanonical wire text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id(uuid::Uuid);

impl Id {
    pub fn from_uuid(value: uuid::Uuid) -> Result<Self, &'static str> {
        if value.is_nil() {
            Err("identity must not be nil")
        } else {
            Ok(Self(value))
        }
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::str::FromStr for Id {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let uuid = uuid::Uuid::parse_str(text).map_err(|e| e.to_string())?;
        let id = Self::from_uuid(uuid).map_err(str::to_owned)?;
        if id.to_string() != text {
            return Err("expected lowercase hyphenated UUID".into());
        }
        Ok(id)
    }
}

impl Serialize for Id {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

impl JsonSchema for Id {
    fn schema_name() -> Cow<'static, str> {
        "Id".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string", "format": "uuid",
            "pattern": "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
            "not": { "const": "00000000-0000-0000-0000-000000000000" },
            "description": "Non-nil canonical UUID; opaque to clients."
        })
    }
}

/// Canonical signed life/counter values for presentation clients.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct I64(pub i64);
impl fmt::Display for I64 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl From<i64> for I64 {
    fn from(value: i64) -> Self {
        Self(value)
    }
}
impl Serialize for I64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}
impl<'de> Deserialize<'de> for I64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let value = text.parse::<i64>().map_err(de::Error::custom)?;
        if value.to_string() != text {
            return Err(de::Error::custom("expected canonical signed decimal text"));
        }
        Ok(Self(value))
    }
}
impl JsonSchema for I64 {
    fn schema_name() -> Cow<'static, str> {
        "I64".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        fn bounded(max: &str) -> String {
            let mut alternatives = vec!["[1-9][0-9]{0,17}".to_owned(), max.to_owned()];
            for (i, digit) in max.bytes().enumerate() {
                let low = if i == 0 { b'1' } else { b'0' };
                if digit > low {
                    alternatives.push(format!(
                        "{}[{}-{}][0-9]{{{}}}",
                        &max[..i],
                        char::from(low),
                        char::from(digit - 1),
                        max.len() - i - 1
                    ));
                }
            }
            alternatives.join("|")
        }
        json_schema!({"type":"string","pattern":format!("^(0|({})|-({}))$",bounded("9223372036854775807"),bounded("9223372036854775808")),"maxLength":20,"description":"Canonical decimal i64; never parse as a JavaScript Number."})
    }
}
