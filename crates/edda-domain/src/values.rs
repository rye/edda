//! Canonical values. Constructors and deserialization enforce the same bounds.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{fmt, str::FromStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SystemAddress(u64);
impl SystemAddress {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }
    pub const fn get(self) -> u64 {
        self.0
    }
}
impl fmt::Display for SystemAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl FromStr for SystemAddress {
    type Err = anyhow::Error;
    fn from_str(value: &str) -> Result<Self> {
        ensure!(
            !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
            "invalid unsigned system address"
        );
        Ok(Self(
            value.parse().context("system address outside u64 range")?,
        ))
    }
}
impl Serialize for SystemAddress {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}
impl<'de> Deserialize<'de> for SystemAddress {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

macro_rules! internal_id {
    ($($name:ident),+) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from="i64", into="i64")]
        pub struct $name(i64);
        impl $name {
            pub fn new(value:i64) -> Result<Self> { ensure!(value>0,"internal ID must be positive"); Ok(Self(value)) }
            pub const fn get(self) -> i64 { self.0 }
        }
        impl TryFrom<i64> for $name { type Error=anyhow::Error; fn try_from(value:i64)->Result<Self> {Self::new(value)} }
        impl From<$name> for i64 { fn from(value:$name)->Self {value.0} }
    )+};
}
internal_id!(SystemId, BodyId);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GameBodyId(pub u64);

macro_rules! bounded_value {
    ($name:ident, $max:expr) => {
        #[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize)]
        #[serde(try_from = "f64", into = "f64")]
        pub struct $name(f64);
        impl $name {
            pub fn new(value: f64) -> Result<Self> {
                ensure!(
                    value.is_finite() && (0.0..=$max).contains(&value),
                    "invalid {} value",
                    stringify!($name)
                );
                Ok(Self(value))
            }
            pub const fn get(self) -> f64 {
                self.0
            }
        }
        impl TryFrom<f64> for $name {
            type Error = anyhow::Error;
            fn try_from(value: f64) -> Result<Self> {
                Self::new(value)
            }
        }
        impl From<$name> for f64 {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}
bounded_value!(RadiusLy, f64::MAX);
bounded_value!(ArrivalDistanceLs, f64::MAX);
bounded_value!(TemperatureK, f64::MAX);
bounded_value!(MaterialPercent, 100.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MaterialCount(u64);
impl MaterialCount {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }
    pub const fn get(self) -> u64 {
        self.0
    }
    pub fn checked_delta(self, delta: i64) -> Result<Self> {
        let value = i128::from(self.0) + i128::from(delta);
        Ok(Self(
            u64::try_from(value).context("inventory delta outside valid count range")?,
        ))
    }
}

macro_rules! opaque_id {
    ($($name:ident),+) => {$(
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from="String", into="String")]
        pub struct $name(String);
        impl $name {
            pub fn new(value:impl Into<String>)->Result<Self> {
                let value=value.into();
                ensure!(!value.is_empty() && value.len()<=128 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)),"invalid opaque ID");
                Ok(Self(value))
            }
            pub fn as_str(&self)->&str {&self.0}
        }
        impl TryFrom<String> for $name {type Error=anyhow::Error; fn try_from(value:String)->Result<Self> {Self::new(value)} }
        impl From<$name> for String {fn from(value:$name)->Self {value.0} }
    )+};
}
opaque_id!(
    CollectorId,
    CommanderId,
    EventId,
    SnapshotId,
    ImportRunId,
    DemandId
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaterialCategory {
    Raw,
    Manufactured,
    Encoded,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct MaterialKey(String);
impl MaterialKey {
    pub fn new(value: &str) -> Result<Self> {
        ensure!(
            !value.is_empty()
                && value.len() <= 64
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "invalid material key"
        );
        Ok(Self(value.to_ascii_lowercase()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// Unknown keys remain unresolved; never map by fuzzy/localized labels.
    pub fn raw_grade(&self) -> Option<u8> {
        RAW_MATERIALS
            .iter()
            .find_map(|(key, grade)| (*key == self.0).then_some(*grade))
    }
}
impl TryFrom<String> for MaterialKey {
    type Error = anyhow::Error;
    fn try_from(value: String) -> Result<Self> {
        Self::new(&value)
    }
}
impl From<MaterialKey> for String {
    fn from(value: MaterialKey) -> Self {
        value.0
    }
}

/// Raw-material definitions from EDCD/FDevIDs material.csv, checked 2026-10-25.
/// https://github.com/EDCD/FDevIDs/blob/master/material.csv
/// Versioned facts only; trading-family semantics are intentionally absent.
pub const RAW_MATERIAL_REGISTRY_VERSION: &str = "edcd-raw-2026-10-25-v1";
pub const RAW_MATERIALS: &[(&str, u8)] = &[
    ("antimony", 4),
    ("arsenic", 2),
    ("boron", 3),
    ("cadmium", 3),
    ("carbon", 1),
    ("chromium", 2),
    ("germanium", 2),
    ("iron", 1),
    ("lead", 1),
    ("manganese", 2),
    ("mercury", 3),
    ("molybdenum", 3),
    ("nickel", 1),
    ("niobium", 3),
    ("phosphorus", 1),
    ("polonium", 4),
    ("rhenium", 1),
    ("ruthenium", 4),
    ("selenium", 4),
    ("sulphur", 1),
    ("technetium", 4),
    ("tellurium", 4),
    ("tin", 3),
    ("tungsten", 3),
    ("vanadium", 2),
    ("yttrium", 4),
    ("zinc", 2),
    ("zirconium", 2),
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", content = "value", rename_all = "snake_case")]
pub enum Presence<T> {
    Unknown,
    ReportedPresent(T),
    ReportedAbsent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderKey {
    pub provider: String,
    pub entity_kind: String,
    pub external_key: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservationRef {
    pub schema_version: u16,
    pub provider_key: ProviderKey,
    pub artifact_id: Option<String>,
    pub observed_at: Option<String>,
    pub imported_at: String,
    pub raw_record_sha256: Option<String>,
}
impl ObservationRef {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == 1,
            "unsupported observation reference version"
        );
        for value in [
            &self.provider_key.provider,
            &self.provider_key.entity_kind,
            &self.provider_key.external_key,
            &self.imported_at,
        ] {
            ensure!(
                !value.is_empty() && value.len() <= 4096,
                "invalid observation reference field"
            );
        }
        if let Some(digest) = &self.raw_record_sha256 {
            ensure!(
                digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid record digest"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_roundtrip_has_unsigned_precision_and_string_wire_format() {
        let address = SystemAddress::new(u64::MAX);
        let encoded = serde_json::to_string(&address).unwrap();
        assert_eq!(encoded, "\"18446744073709551615\"");
        assert_eq!(
            serde_json::from_str::<SystemAddress>(&encoded).unwrap(),
            address
        );
        for bad in ["\"-1\"", "\"18446744073709551616\"", "1.0", "\" 1\""] {
            assert!(serde_json::from_str::<SystemAddress>(bad).is_err());
        }
    }
    #[test]
    fn invalid_units_and_inventory_underflow_are_rejected() {
        assert!(RadiusLy::new(f64::NAN).is_err());
        assert!(TemperatureK::new(-1.0).is_err());
        assert!(ArrivalDistanceLs::new(f64::INFINITY).is_err());
        assert!(serde_json::from_str::<MaterialPercent>("100.01").is_err());
        assert!(MaterialCount::new(0).checked_delta(-1).is_err());
        assert!(serde_json::from_str::<MaterialCount>("-1").is_err());
        assert!(SystemId::new(0).is_err());
    }
    #[test]
    fn raw_keys_are_canonical_but_unknowns_remain_unresolved() {
        assert_eq!(MaterialKey::new("Polonium").unwrap().raw_grade(), Some(4));
        assert_eq!(MaterialKey::new("selenium").unwrap().raw_grade(), Some(4));
        assert_eq!(MaterialKey::new("unobtainium").unwrap().raw_grade(), None);
        assert!(MaterialKey::new("Polonium; DROP").is_err());
        assert_eq!(RAW_MATERIALS.len(), 28);
        assert_ne!(
            serde_json::to_string(&Presence::<u8>::Unknown).unwrap(),
            serde_json::to_string(&Presence::<u8>::ReportedAbsent).unwrap()
        );
    }
}
