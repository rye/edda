//! The typed form of the station facts that `answer` in `station.rs` selects.
use super::Pad;
use crate::Place;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, FixedOffset};
use edd_galaxy_model::address::SystemAddress;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};
use serde_json::{Map, Number, Value};

/// The number by which the game knows a station, its market ID. In JSON it is a string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct StationId(i64);

impl StationId {
	/// A market ID as the game gives it.
	#[must_use]
	pub const fn new(id: i64) -> Self {
		Self(id)
	}

	/// The ID as a number.
	#[must_use]
	pub const fn get(self) -> i64 {
		self.0
	}
}

impl TryFrom<String> for StationId {
	type Error = std::num::ParseIntError;
	fn try_from(value: String) -> std::result::Result<Self, Self::Error> {
		value.parse().map(Self)
	}
}

impl From<StationId> for String {
	fn from(id: StationId) -> Self {
		id.0.to_string()
	}
}

/// When somebody reported something. It keeps the text that the database gave, so JSON has
/// the same text again.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct ObservationTime {
	text: String,
	instant: DateTime<FixedOffset>,
}

impl ObservationTime {
	/// The time to compare or calculate with.
	#[must_use]
	pub const fn instant(&self) -> DateTime<FixedOffset> {
		self.instant
	}

	/// The text that is in the JSON, in the format of RFC 3339.
	#[must_use]
	pub fn as_str(&self) -> &str {
		&self.text
	}
}

impl TryFrom<String> for ObservationTime {
	type Error = chrono::ParseError;
	fn try_from(text: String) -> std::result::Result<Self, Self::Error> {
		let instant = DateTime::parse_from_rfc3339(&text)?;
		Ok(Self { text, instant })
	}
}

impl From<ObservationTime> for String {
	fn from(time: ObservationTime) -> Self {
		time.text
	}
}

/// A finite measurement that serializes as the number the SQL answer had.
///
/// Integers stay integers, and decimals keep trailing zeros such as `3.00`.
/// Only the notation of a tiny value can differ: `-0.0000012` becomes `-1.2e-6`,
/// which is the same number.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(try_from = "Number", into = "Number")]
pub struct Measurement {
	wire: Number,
	value: f64,
}

impl Measurement {
	/// The value, in the unit documented on the containing field.
	#[must_use]
	pub const fn get(&self) -> f64 {
		self.value
	}
}

impl TryFrom<Number> for Measurement {
	type Error = anyhow::Error;
	fn try_from(wire: Number) -> Result<Self> {
		let value = wire
			.as_f64()
			.filter(|n| n.is_finite())
			.context("nonfinite measurement")?;
		Ok(Self { wire, value })
	}
}

impl From<Measurement> for Number {
	fn from(value: Measurement) -> Self {
		value.wire
	}
}

// All these keys are always present in the SQL object, even for unknown data.
fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
	deserializer: D,
) -> std::result::Result<Option<T>, D::Error> {
	Option::deserialize(deserializer)
}

mod address {
	use super::{Deserialize, Deserializer, Serializer, SystemAddress};
	#[expect(
		clippy::trivially_copy_pass_by_ref,
		reason = "Serde with adapter requires a reference"
	)]
	pub(super) fn serialize<S: Serializer>(
		address: &SystemAddress,
		serializer: S,
	) -> Result<S::Ok, S::Error> {
		serializer.collect_str(address)
	}

	pub(super) fn deserialize<'de, D: Deserializer<'de>>(
		deserializer: D,
	) -> Result<SystemAddress, D::Error> {
		let text = String::deserialize(deserializer)?;
		let value = text.parse::<i64>().map_err(serde::de::Error::custom)?;
		SystemAddress::from_i64(value)
			.ok_or_else(|| serde::de::Error::custom("invalid system address"))
	}
}

/// The system at the station's last reported place.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StationSystem {
	/// Game system address, encoded as a decimal string.
	#[serde(with = "address")]
	pub address: SystemAddress,
	/// The name of the system, as reported or worked out from the address. Null if neither
	/// is known.
	#[serde(deserialize_with = "nullable")]
	pub name: Option<String>,
	/// Position in light-years from Sol, in x, y, z order.
	pub position_ly: [Measurement; 3],
}

impl StationSystem {
	/// The address and position together.
	#[must_use]
	pub fn place(&self) -> Place {
		Place {
			address: self.address,
			position_ly: self.position_ly.each_ref().map(Measurement::get),
		}
	}
}

/// Last reported counts of landing pads; null is unknown, zero means none.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StationPads {
	#[serde(deserialize_with = "nullable")]
	/// Count of small pads.
	pub small: Option<i16>,
	#[serde(deserialize_with = "nullable")]
	/// Count of medium pads.
	pub medium: Option<i16>,
	#[serde(deserialize_with = "nullable")]
	/// Count of large pads.
	pub large: Option<i16>,
}

/// What was last reported of one station. A fact that nobody reported is `None`, and null
/// in JSON.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct StationFacts {
	/// Game market ID of the station, independent of its current system.
	pub id: StationId,
	/// Reported name, for a carrier with its call sign, when known.
	#[serde(deserialize_with = "nullable")]
	pub name: Option<String>,
	/// The type of the station, for example `coriolis`.
	#[serde(rename = "type", deserialize_with = "nullable")]
	pub station_type: Option<String>,
	/// Null when no matching system record is known.
	#[serde(deserialize_with = "nullable")]
	pub system: Option<StationSystem>,
	/// Arrival distance from the main star in light-seconds.
	#[serde(deserialize_with = "nullable")]
	pub arrival_ls: Option<Measurement>,
	/// Game body identifier within the system, encoded as a number.
	#[serde(deserialize_with = "nullable")]
	pub body_id: Option<i16>,
	/// Planetary latitude in degrees.
	#[serde(deserialize_with = "nullable")]
	pub latitude_deg: Option<Measurement>,
	/// Planetary longitude in degrees.
	#[serde(deserialize_with = "nullable")]
	pub longitude_deg: Option<Measurement>,
	/// Last reported controlling minor faction.
	#[serde(deserialize_with = "nullable")]
	pub faction: Option<String>,
	#[serde(deserialize_with = "nullable")]
	/// Superpower allegiance, if reported.
	pub allegiance: Option<String>,
	#[serde(deserialize_with = "nullable")]
	/// Last reported government.
	pub government: Option<String>,
	/// Primary economy.
	#[serde(deserialize_with = "nullable")]
	pub economy: Option<String>,
	/// Ordered list of reported economy names; null is unknown.
	#[serde(deserialize_with = "nullable")]
	pub economies: Option<Vec<String>>,
	#[serde(deserialize_with = "nullable")]
	/// An unusual condition of the station, for example `damaged` or `under_repairs`. It is
	/// not the state of its faction.
	pub state: Option<String>,
	#[serde(deserialize_with = "nullable")]
	/// Reported docking access policy.
	pub docking_access: Option<String>,
	/// Landing pad counts, including unknown counts.
	pub pads: StationPads,
	/// Largest reported size, or the one that every station of the type has.
	#[serde(deserialize_with = "nullable")]
	pub largest_pad: Option<Pad>,
	/// Reported service names; null and an empty list remain distinct.
	#[serde(deserialize_with = "nullable")]
	pub services: Option<Vec<String>>,
	/// Most recent station observation (not necessarily its position).
	pub updated_at: ObservationTime,
	#[serde(deserialize_with = "nullable")]
	/// Time of last report from a docked commander.
	pub docked_at: Option<ObservationTime>,
	#[serde(deserialize_with = "nullable")]
	/// When the commodity market (not a carrier's bar) was reported.
	pub market_at: Option<ObservationTime>,
	#[serde(deserialize_with = "nullable")]
	/// When the outfitting inventory was reported.
	pub modules_at: Option<ObservationTime>,
	#[serde(deserialize_with = "nullable")]
	/// When the shipyard inventory was reported.
	pub ships_at: Option<ObservationTime>,
}

impl StationFacts {
	/// Whether the station reports the service, by its vocabulary name such as
	/// `technology_broker`. False too if nobody reported the services.
	#[must_use]
	pub fn has_service(&self, name: &str) -> bool {
		let services = self.services.as_deref().unwrap_or_default();
		services.iter().any(|service| service == name)
	}
}

/// What rows with station facts have besides them, and how logs name them.
pub(crate) struct Shape {
	/// For the message to a reader, such as `carrier material`.
	pub(crate) name: &'static str,
	/// The keys next to those of the station.
	pub(crate) offer: &'static [&'static str],
	// Logs leave out messages with run-time values, so each step has a fixed one.
	pub(crate) mismatch: &'static str,
	pub(crate) undecoded: &'static str,
}

impl Shape {
	/// Decodes the rows of an answer.
	///
	/// # Errors
	/// Returns an error for the first row that has other fields than expected.
	pub(crate) fn decode<T: DeserializeOwned>(&self, rows: Vec<Value>) -> Result<Vec<T>> {
		rows.into_iter()
			.enumerate()
			.map(|(i, row)| {
				self.row(row).map_err(|cause| {
					let detail = format!("invalid {} row {}: {cause:#}", self.name, i + 1);
					cause.context(detail)
				})
			})
			.collect()
	}

	/// Decodes one row.
	///
	/// # Errors
	/// Returns an error if the row has other fields than expected.
	pub(crate) fn row<T: DeserializeOwned>(&self, row: Value) -> Result<T> {
		let object = row.as_object().context("expected an object")?;
		self.check(object).context(self.mismatch)?;
		serde_json::from_value(row).context(self.undecoded)
	}

	/// Serde flatten cannot deny unknown fields. Check the SQL object's shape at this
	/// private boundary so a query change cannot silently discard fields.
	fn check(&self, object: &Map<String, Value>) -> Result<()> {
		let expected = || STATION.iter().chain(self.offer);
		for key in expected() {
			ensure!(object.contains_key(*key), "missing field {key}");
		}
		for key in object.keys() {
			ensure!(
				expected().any(|known| known == key),
				"unexpected field {key}"
			);
		}
		Ok(())
	}
}

/// The keys of [`StationFacts`].
const STATION: &[&str] = &[
	"id",
	"name",
	"type",
	"system",
	"arrival_ls",
	"body_id",
	"latitude_deg",
	"longitude_deg",
	"faction",
	"allegiance",
	"government",
	"economy",
	"economies",
	"state",
	"docking_access",
	"pads",
	"largest_pad",
	"services",
	"updated_at",
	"docked_at",
	"market_at",
	"modules_at",
	"ships_at",
];
