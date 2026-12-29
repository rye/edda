//! Typed version of the existing flat carrier-material response.
use crate::Found;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, FixedOffset};
use edd_galaxy_model::address::SystemAddress;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Number, Value};

/// A carrier's game market ID, serialized as its decimal string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct CarrierStationId(i64);

impl CarrierStationId {
	/// The signed database representation of this game market ID.
	#[must_use]
	pub const fn get(self) -> i64 {
		self.0
	}
}

impl TryFrom<String> for CarrierStationId {
	type Error = std::num::ParseIntError;
	fn try_from(value: String) -> std::result::Result<Self, Self::Error> {
		value.parse().map(Self)
	}
}

impl From<CarrierStationId> for String {
	fn from(id: CarrierStationId) -> Self {
		id.0.to_string()
	}
}

/// A reported observation time, preserving PostgreSQL's original JSON spelling
/// (including the offset and fractional-second precision).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct ObservationTime {
	text: String,
	instant: DateTime<FixedOffset>,
}

impl ObservationTime {
	/// The parsed time, with its reported offset.
	#[must_use]
	pub const fn instant(&self) -> DateTime<FixedOffset> {
		self.instant
	}

	/// The exact timestamp text that is serialized in the existing API.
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

/// The system at the carrier's last reported place.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CarrierSystem {
	/// Game system address, encoded as a decimal string.
	#[serde(with = "address")]
	pub address: SystemAddress,
	/// Reported or reconstructed system name; absent if neither is known.
	#[serde(deserialize_with = "nullable")]
	pub name: Option<String>,
	/// Position in light-years from Sol, in x, y, z order.
	pub position_ly: [Measurement; 3],
}

/// Last reported counts of landing pads; null is unknown, zero means none.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CarrierPads {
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

/// Station facts returned with a material offer. Nullable facts are unknown,
/// not proof of absence. They are serialized as null, not omitted.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct CarrierStation {
	/// Game market ID of the station, independent of its current system.
	pub id: CarrierStationId,
	/// Reported carrier name and call sign when known.
	#[serde(deserialize_with = "nullable")]
	pub name: Option<String>,
	/// Station kind, as the vocabulary's display name.
	#[serde(rename = "type", deserialize_with = "nullable")]
	pub station_type: Option<String>,
	/// Null when no matching system record is known.
	#[serde(deserialize_with = "nullable")]
	pub system: Option<CarrierSystem>,
	/// Distance from the search center, rounded to hundredths of light-years.
	pub distance_ly: Measurement,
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
	/// Last reported faction state.
	pub state: Option<String>,
	#[serde(deserialize_with = "nullable")]
	/// Reported docking access policy.
	pub docking_access: Option<String>,
	/// Landing pad counts, including unknown counts.
	pub pads: CarrierPads,
	/// Largest reported size, if known.
	#[serde(deserialize_with = "nullable")]
	pub largest_pad: Option<String>,
	/// Reported service names; null and an empty list remain distinct.
	#[serde(deserialize_with = "nullable")]
	pub services: Option<Vec<String>>,
	/// Most recent station observation (not necessarily its position).
	pub updated_at: ObservationTime,
	#[serde(deserialize_with = "nullable")]
	/// Time of last report from a docked commander.
	pub docked_at: Option<ObservationTime>,
	#[serde(deserialize_with = "nullable")]
	/// When the commodity market (not the bar) was reported.
	pub market_at: Option<ObservationTime>,
	#[serde(deserialize_with = "nullable")]
	/// When the outfitting inventory was reported.
	pub modules_at: Option<ObservationTime>,
	#[serde(deserialize_with = "nullable")]
	/// When the shipyard inventory was reported.
	pub ships_at: Option<ObservationTime>,
}

/// One material offer. Station facts remain flat in serialized answers;
/// Rust callers access the named station summary separately.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct CarrierMaterialRow {
	#[serde(flatten)]
	/// Station facts associated with this offer.
	pub station: CarrierStation,
	/// Material display name (or symbol if unnamed).
	pub material: String,
	/// Credits for one unit.
	pub price: i32,
	/// Number for sale or wanted, depending on the requested side.
	pub quantity: i32,
	/// When the carrier's bar list was reported.
	pub materials_at: ObservationTime,
	/// When its location was reported; the query uses `updated_at` when the
	/// placement observation is not stored separately.
	pub placed_at: ObservationTime,
}

/// The typed answer to a carrier-material search. A partial answer is not a
/// confirmed negative, even if it contains no rows.
#[derive(Clone, Debug, Serialize)]
pub struct CarrierMaterialFound {
	/// Offers in the requested order, up to the requested result limit.
	pub rows: Vec<CarrierMaterialRow>,
	/// Whether the rows are all or the best of those within the radius.
	pub search_complete: bool,
	/// Nothing is missing that is nearer than this distance in light-years.
	pub searched_radius_ly: f64,
}

impl TryFrom<Found> for CarrierMaterialFound {
	type Error = anyhow::Error;

	fn try_from(found: Found) -> Result<Self> {
		let rows = found
			.rows
			.into_iter()
			.enumerate()
			.map(|(i, row)| {
				decode(row).map_err(|cause| {
					let detail = format!("invalid carrier material row {}: {cause:#}", i + 1);
					cause.context(detail)
				})
			})
			.collect::<Result<_>>()?;
		Ok(Self {
			rows,
			search_complete: found.search_complete,
			searched_radius_ly: found.searched_radius_ly,
		})
	}
}

fn decode(row: Value) -> Result<CarrierMaterialRow> {
	// Logs leave out messages with run-time values, so each step has a fixed one.
	let object = row.as_object().context("expected an object")?;
	check_fields(object).context("carrier row shape mismatch")?;
	serde_json::from_value(row).context("decode carrier material fields")
}

/// Serde flatten cannot deny unknown fields. Check the SQL object's shape at this
/// private boundary so a query change cannot silently discard fields.
fn check_fields(object: &Map<String, Value>) -> Result<()> {
	const KEYS: &[&str] = &[
		"id",
		"name",
		"type",
		"system",
		"distance_ly",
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
		"material",
		"price",
		"quantity",
		"materials_at",
		"placed_at",
	];
	for key in KEYS {
		ensure!(object.contains_key(*key), "missing field {key}");
	}
	for key in object.keys() {
		ensure!(KEYS.contains(&key.as_str()), "unexpected field {key}");
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		Near,
		measure::{self, Answer, Meter},
	};
	use serde_json::json;

	fn offer(sparse: bool) -> Value {
		let mut row = json!({
			"id": "9007199254740999", "name": "Explorer Q1A-B2C",
			"type": "Drake-Class Carrier",
			"system": {"address": "9007199254740993", "name": "Sol",
				"position_ly": [1, -2.25, 3]},
			"distance_ly": 3.27, "arrival_ls": 1042,
			"body_id": 12, "latitude_deg": 15.5, "longitude_deg": -42,
			"faction": "Example faction", "allegiance": "Independent",
			"government": "Cooperative", "economy": "Service",
			"economies": ["Service", "Industrial"], "state": "None",
			"docking_access": "All", "pads": {"small": 0, "medium": 4, "large": 8},
			"largest_pad": "large", "services": [],
			"updated_at": "2026-01-03T12:00:00.1234+00:00",
			"docked_at": "2026-01-02T08:00:00+00:00",
			"market_at": "2026-01-02T09:00:00+00:00",
			"modules_at": "2026-01-02T10:00:00+00:00", "ships_at": null,
			"material": "Aerogel", "price": 1234, "quantity": 12,
			"materials_at": "2026-01-03T10:22:03.1+00:00",
			"placed_at": "2026-01-01T08:00:00+00:00"
		});
		if sparse {
			for key in [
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
				"largest_pad",
				"services",
				"docked_at",
				"market_at",
				"modules_at",
			] {
				row[key] = Value::Null;
			}
			row["pads"] = json!({"small": null, "medium": null, "large": null});
			// The SQL coalesces a missing placement observation to updated_at.
			row["placed_at"] = row["updated_at"].clone();
		}
		row
	}

	#[test]
	fn full_and_sparse_offers_round_trip_without_wire_drift() {
		for sparse in [false, true] {
			let wire = offer(sparse);
			let row = decode(wire.clone()).unwrap();
			assert_eq!(row.station.id.get(), 9_007_199_254_740_999);
			assert_eq!(row.price, 1234);
			assert_eq!(row.quantity, 12);
			assert_eq!(row.material, "Aerogel");
			assert_eq!(row.station.distance_ly.get(), 3.27);
			assert_eq!(
				row.station.services,
				if sparse { None } else { Some(vec![]) }
			);
			assert_ne!(row.materials_at.instant(), row.placed_at.instant());
			assert_eq!(row.placed_at == row.station.updated_at, sparse);
			assert_eq!(row.station.system.is_none(), sparse);
			assert_eq!(serde_json::to_value(row).unwrap(), wire);
		}
	}

	#[test]
	fn missing_or_wrong_shaped_fields_are_errors() {
		for key in ["price", "name", "services", "placed_at"] {
			let mut wire = offer(false);
			wire.as_object_mut().unwrap().remove(key);
			let error = refusal(wire);
			assert!(error.to_string().contains(&format!("missing field {key}")));
			assert_eq!(fixed_message(&error), Some("carrier row shape mismatch"));
		}
		for (key, value) in [
			("price", json!("1234")),
			("quantity", json!(1.5)),
			("material", Value::Null),
			("placed_at", json!("not-a-time")),
			("system", json!({"address": "2"})),
			("pads", json!({"small": null, "medium": null})),
		] {
			let mut wire = offer(false);
			wire[key] = value;
			let error = refusal(wire);
			assert!(error.to_string().contains("row 2"));
			assert_eq!(
				fixed_message(&error),
				Some("decode carrier material fields")
			);
		}
		let mut wire = offer(false);
		wire["unexpected"] = json!(true);
		let error = refusal(wire);
		assert!(error.to_string().contains("unexpected field unexpected"));
		assert_eq!(fixed_message(&error), Some("carrier row shape mismatch"));
	}

	/// The error for an answer whose second row is this one.
	fn refusal(wire: Value) -> anyhow::Error {
		let answer = Found {
			rows: vec![offer(true), wire],
			search_complete: false,
			searched_radius_ly: 1.0,
		};
		CarrierMaterialFound::try_from(answer).unwrap_err()
	}

	/// The part of an error that a log may show.
	fn fixed_message(error: &anyhow::Error) -> Option<&'static str> {
		error.downcast_ref().copied()
	}

	#[test]
	fn measurements_keep_their_value_and_usual_spelling() {
		for (from_sql, spelled) in [
			("3.00", "3.00"),
			("12.50", "12.50"),
			("0.00", "0.00"),
			("-42", "-42"),
			("25.21875", "25.21875"),
			("-0.0000012", "-1.2e-6"),
		] {
			let mut wire = offer(false);
			wire["latitude_deg"] = serde_json::from_str(from_sql).unwrap();
			let row = decode(wire).unwrap();
			let latitude = row.station.latitude_deg.as_ref().unwrap().get();
			assert_eq!(latitude, from_sql.parse::<f64>().unwrap());
			let wire = serde_json::to_value(row).unwrap();
			assert_eq!(wire["latitude_deg"].to_string(), spelled);
		}
	}

	#[tokio::test]
	async fn envelopes_and_outline_keep_complete_and_partial_answers_distinct() {
		let near = Near::new([0.0; 3], 100.0, 3).unwrap();
		for (rows, search_complete, searched_radius_ly) in [
			(vec![], true, 100.0),
			(vec![], false, 10.0),
			(vec![offer(false), offer(true)], false, 10.0),
		] {
			let previous = Found {
				rows,
				search_complete,
				searched_radius_ly,
			};
			let typed = CarrierMaterialFound::try_from(previous.clone()).unwrap();
			assert_eq!(typed.reach(), previous.reach());
			assert_eq!(
				serde_json::to_value(&typed).unwrap(),
				serde_json::to_value(&previous).unwrap()
			);
			let before = Meter::with_outline();
			let after = Meter::with_outline();
			before
				.scope(async { measure::outlined(&previous, &near) })
				.await
				.unwrap();
			after
				.scope(async { measure::outlined(&typed, &near) })
				.await
				.unwrap();
			assert_eq!(before.outline(), after.outline());
		}
	}
}
