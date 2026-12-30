//! Typed version of the existing flat carrier-material response.
use crate::{Found, Measurement, ObservationTime, StationFacts, station::Shape};
use anyhow::Result;
use serde::{Deserialize, Serialize};

const SHAPE: Shape = Shape {
	name: "carrier material",
	offer: &[
		"distance_ly",
		"material",
		"price",
		"quantity",
		"materials_at",
		"placed_at",
	],
	mismatch: "carrier row shape mismatch",
	undecoded: "decode carrier material fields",
};

/// One material offer. Station facts remain flat in serialized answers;
/// Rust callers access the named station summary separately.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct CarrierMaterialRow {
	#[serde(flatten)]
	/// Station facts associated with this offer.
	pub station: StationFacts,
	/// Distance from the search center, rounded to hundredths of light-years.
	pub distance_ly: Measurement,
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
		Ok(Self {
			rows: SHAPE.decode(found.rows)?,
			search_complete: found.search_complete,
			searched_radius_ly: found.searched_radius_ly,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		Near,
		measure::{self, Answer, Meter},
	};
	use serde_json::{Value, json};

	fn decode(row: Value) -> Result<CarrierMaterialRow> {
		Ok(SHAPE.decode(vec![row])?.remove(0))
	}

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
			assert_eq!(row.distance_ly.get(), 3.27);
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
