//! The checked values that the crate root lists.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{fmt, str::FromStr};

/// The number by which the game identifies a system.
///
/// It is the `SystemAddress` of the journal and the `id64` of public sources. It uses all
/// 64 bits, and many JSON readers round such large numbers. So in JSON it is a text with
/// decimal digits, and a number is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SystemAddress(u64);
impl SystemAddress {
	/// Takes any number. Whether a system has this address is not checked.
	#[must_use]
	pub const fn new(value: u64) -> Self {
		Self(value)
	}
	/// The address as a number.
	#[must_use]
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
        /// The number of a row in the material catalog, which is greater than zero.
        ///
        /// It has nothing to do with the numbers of the game. Another database gives
        /// other numbers.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from="i64", into="i64")]
        pub struct $name(i64);
        impl $name {
            /// Takes an ID of the database, which is positive.
            ///
            /// # Errors
            ///
            /// Returns an error if the value is zero or negative.
            pub fn new(value:i64) -> Result<Self> { ensure!(value>0,"internal ID must be positive"); Ok(Self(value)) }
            /// The number of the row.
            pub const fn get(self) -> i64 { self.0 }
        }
        impl TryFrom<i64> for $name { type Error=anyhow::Error; fn try_from(value:i64)->Result<Self> {Self::new(value)} }
        impl From<$name> for i64 { fn from(value:$name)->Self {value.0} }
    )+};
}
internal_id!(SystemId, BodyId);

/// The number of a body within its system, called `BodyID` in the journal.
///
/// Every system counts from 0, so it takes the system's address too to identify a body.
/// Barycenters, which are points and not bodies, have such numbers too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GameBodyId(
	/// The number as the journal has it.
	pub u64,
);

macro_rules! bounded_value {
	($name:ident, $max:expr) => {
		/// A finite number that is not negative.
		///
		/// The name of the type ends with the unit: `Ly` for light-years, `Ls` for
		/// light-seconds, `K` for kelvins, and `Percent`, which can't be above 100. The
		/// others have no upper limit.
		#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize)]
		#[serde(try_from = "f64", into = "f64")]
		pub struct $name(f64);
		impl $name {
			/// Takes a finite number that is not negative and not too large for this type.
			///
			/// # Errors
			///
			/// Returns an error if the value is outside that range.
			pub fn new(value: f64) -> Result<Self> {
				ensure!(
					value.is_finite() && (0.0..=$max).contains(&value),
					"invalid {} value",
					stringify!($name)
				);
				Ok(Self(value))
			}
			/// The number, in the unit of the type.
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

/// How many units of a material a commander has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MaterialCount(u64);
impl MaterialCount {
	/// Takes any count. The limits of the game's storage are not checked.
	#[must_use]
	pub const fn new(value: u64) -> Self {
		Self(value)
	}
	/// The number of units.
	#[must_use]
	pub const fn get(self) -> u64 {
		self.0
	}
	/// Adds a change to the count, or subtracts it if it is negative.
	///
	/// # Errors
	///
	/// Returns an error if the result is below zero or does not fit into 64 bits. The
	/// count itself is never changed: the result is a new one.
	pub fn checked_delta(self, delta: i64) -> Result<Self> {
		let value = i128::from(self.0) + i128::from(delta);
		Ok(Self(
			u64::try_from(value).context("inventory delta outside valid count range")?,
		))
	}
}

macro_rules! opaque_id {
    ($($name:ident),+) => {$(
        /// An ID that is compared as a whole, and that no program should take apart.
        ///
        /// Two IDs are the same only if every character is, including the case. The [crate
        /// page](crate#values) says what the types identify.
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from="String", into="String")]
        pub struct $name(String);
        impl $name {
            /// Takes an ID of up to 128 ASCII letters, digits, `-`, `_`, `.` and `:`.
            ///
            /// # Errors
            ///
            /// Returns an error if the text is empty, too long, or has another character.
            pub fn new(value:impl Into<String>)->Result<Self> {
                let value=value.into();
                ensure!(!value.is_empty() && value.len()<=128 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)),"invalid opaque ID");
                Ok(Self(value))
            }
            /// The ID as text.
            pub fn as_str(&self)->&str {&self.0}
        }
        impl std::str::FromStr for $name {type Err=anyhow::Error; fn from_str(value:&str)->Result<Self> {Self::new(value)} }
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

/// The name by which the game's files identify a material, in lowercase.
///
/// For example, it is `polonium`. It is not the name that the game shows in the language
/// of the player. Valid text is accepted even if no such material is known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct MaterialKey(String);
impl MaterialKey {
	/// Takes the symbol of a material, and makes it lowercase.
	///
	/// # Errors
	///
	/// Returns an error if the text is empty, longer than 64 characters, or has other characters
	/// than ASCII letters, digits and `_`.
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
	/// The name in lowercase.
	#[must_use]
	pub fn as_str(&self) -> &str {
		&self.0
	}
	/// The grade of a raw material, from 1 to 4. A higher grade is rarer.
	///
	/// `None` means that [`RAW_MATERIALS`] does not have the name. It can then be a
	/// material that is not raw, a new one, or a mistake.
	#[must_use]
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

/// The version of [`RAW_MATERIALS`]. It changes when an entry does.
pub const RAW_MATERIAL_REGISTRY_VERSION: &str = "edcd-raw-2026-10-25-v1";
/// The raw materials of the game with their grade from 1 to 4, in alphabetical order.
///
/// They were copied from the community's list
/// <https://github.com/EDCD/FDevIDs/blob/master/material.csv>, last on 2026-10-25. The
/// names are in the form of a [`MaterialKey`] and use the game's spelling, for example
/// `sulphur`. The list does not say which materials a trader exchanges for each other.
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

/// Whether something is there, when nobody may have said so.
///
/// In JSON it is an object with a `status`, for example `reported_absent`, and for
/// something that is present also a `value`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", content = "value", rename_all = "snake_case")]
pub enum Presence<T> {
	/// No source said anything about it.
	Unknown,
	/// A source said that it is there.
	ReportedPresent(
		/// What the source said.
		T,
	),
	/// A source said that it is not there.
	ReportedAbsent,
}

/// How a source identifies one of its records.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderKey {
	/// The source, for example `spansh`.
	pub provider: String,
	/// What kind of thing the record is about, for example a system or a body.
	pub entity_kind: String,
	/// The ID that the source gave the record.
	pub external_key: String,
}
/// Where a fact comes from: the record of a source, and when it was seen.
///
/// Values that were read from JSON are not checked until [`validate`](Self::validate) is
/// called.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservationRef {
	/// The version of this format. [`validate`](Self::validate) accepts only 1.
	pub schema_version: u16,
	/// The record that states the fact.
	pub provider_key: ProviderKey,
	/// The file or answer that contained the record, if that was kept.
	pub artifact_id: Option<String>,
	/// When the source says that the fact was seen, if it does.
	pub observed_at: Option<String>,
	/// When Eddington took the record over.
	pub imported_at: String,
	/// The SHA-256 digest of the record as it came from the source, in 64 hex digits.
	///
	/// `None` if it was not computed.
	pub raw_record_sha256: Option<String>,
}
impl ObservationRef {
	/// Checks the version, the required texts and the form of the digest.
	///
	/// It does not check that the times are times, that the digest fits a record, or
	/// [`artifact_id`](Self::artifact_id).
	///
	/// # Errors
	///
	/// Returns an error if the version is not 1, a text of
	/// [`provider_key`](Self::provider_key) or [`imported_at`](Self::imported_at) is
	/// empty or longer than 4096 bytes, or the digest is not 64 hex digits.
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
			serde_json::from_str::<SystemAddress>(bad).unwrap_err();
		}
	}
	#[test]
	fn invalid_units_and_inventory_underflow_are_rejected() {
		RadiusLy::new(f64::NAN).unwrap_err();
		TemperatureK::new(-1.0).unwrap_err();
		ArrivalDistanceLs::new(f64::INFINITY).unwrap_err();
		serde_json::from_str::<MaterialPercent>("100.01").unwrap_err();
		MaterialCount::new(0).checked_delta(-1).unwrap_err();
		serde_json::from_str::<MaterialCount>("-1").unwrap_err();
		SystemId::new(0).unwrap_err();
	}
	#[test]
	fn raw_keys_are_canonical_but_unknowns_remain_unresolved() {
		assert_eq!(MaterialKey::new("Polonium").unwrap().raw_grade(), Some(4));
		assert_eq!(MaterialKey::new("selenium").unwrap().raw_grade(), Some(4));
		assert_eq!(MaterialKey::new("unobtainium").unwrap().raw_grade(), None);
		MaterialKey::new("Polonium; DROP").unwrap_err();
		assert_eq!(RAW_MATERIALS.len(), 28);
		assert_ne!(
			serde_json::to_string(&Presence::<u8>::Unknown).unwrap(),
			serde_json::to_string(&Presence::<u8>::ReportedAbsent).unwrap()
		);
	}
}
