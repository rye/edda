//! Typed version of the flat response of the station search.
use super::{Measurement, Shape, StationFacts};
use crate::{BrokerDetails, Found};
use anyhow::Result;
use serde::{Deserialize, Serialize};

const SHAPE: Shape = Shape {
	name: "station",
	offer: &["distance_ly"],
	mismatch: "station row shape mismatch",
	undecoded: "decode station fields",
};

/// One station near the center of the search. In JSON the facts of the station are beside
/// the other fields.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct StationRow {
	/// What is known of the station.
	#[serde(flatten)]
	pub station: StationFacts,
	/// Distance from the search center, rounded to hundredths of light-years.
	pub distance_ly: Measurement,
	/// What is known of the station's technology broker. Left out if the station
	/// reports none and no report names it.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub technology_broker: Option<BrokerDetails>,
}

/// The answer of [`find_stations`](crate::find_stations).
///
/// [`Found`] explains what an answer means that is not complete.
#[derive(Clone, Debug, Serialize)]
pub struct StationFound {
	/// Stations, nearest first, up to the requested result limit.
	pub rows: Vec<StationRow>,
	/// Whether the rows are all or the nearest of those within the radius.
	pub search_complete: bool,
	/// How far from the center everything was looked at, in light-years.
	pub searched_radius_ly: f64,
}

impl TryFrom<Found> for StationFound {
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
	use crate::{broker::fixtures, market::row::tests::offer};
	use serde_json::{Value, json};

	/// A station as the SQL gives it: an offer without its commodity.
	fn station(sparse: bool) -> Value {
		let mut row = offer(sparse);
		let fields = row.as_object_mut().unwrap();
		for key in ["commodity", "buy_price", "sell_price", "supply", "demand"] {
			fields.remove(key).unwrap();
		}
		row
	}

	fn decode(row: Value) -> Result<StationRow> {
		Ok(SHAPE.decode(vec![row])?.remove(0))
	}

	#[test]
	fn full_and_sparse_stations_round_trip_without_wire_drift() {
		for sparse in [false, true] {
			let wire = station(sparse);
			let row = decode(wire.clone()).unwrap();
			assert_eq!(row.station.id.get(), 128_016_640);
			assert_eq!(row.station.system.is_none(), sparse);
			assert_eq!(row.technology_broker, None);
			assert_eq!(serde_json::to_value(row).unwrap(), wire);
		}
	}

	#[test]
	fn a_changed_query_is_an_error_and_not_an_empty_answer() {
		let mut wire = station(false);
		let fields = wire.as_object_mut().unwrap();
		let system = fields.remove("system").unwrap();
		fields.insert("place".into(), system);
		let error = decode(wire).unwrap_err();
		assert!(error.to_string().contains("missing field system"));
		let logged = error.downcast_ref::<&'static str>().copied();
		assert_eq!(logged, Some("station row shape mismatch"));
	}

	#[test]
	fn a_broker_is_written_next_to_the_station() {
		let mut row = decode(station(false)).unwrap();
		let now = fixtures::NOW.parse().unwrap();
		row.technology_broker = fixtures::reports().describe(4, false, now, None);
		let wire = serde_json::to_value(&row).unwrap();
		assert_eq!(
			wire["technology_broker"],
			json!({"type": "guardian", "status": "verified",
				"observed_at": "2026-05-10T00:00:00Z", "contradicted": false,
				"evidence": [{"type": "guardian", "source": "journal_unlock",
					"observed_at": "2026-05-10T00:00:00Z"}],
				"age_hours": 528.0,
				"observed_unlocks": [{"item": "Int_GuardianFSDBooster_Size1",
					"name": "Guardian FSD Booster", "observed_at": "2026-05-10T00:00:00Z"}]})
		);
		assert_eq!(serde_json::from_value::<StationRow>(wire).unwrap(), row);
	}
}
