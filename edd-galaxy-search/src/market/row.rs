//! Typed version of the flat response of the market search.
use crate::{BrokerSummary, Found, Measurement, StationFacts, station::Shape};
use anyhow::Result;
use serde::{Deserialize, Serialize};

const SHAPE: Shape = Shape {
	name: "market",
	offer: &[
		"distance_ly",
		"commodity",
		"buy_price",
		"sell_price",
		"supply",
		"demand",
	],
	mismatch: "market row shape mismatch",
	undecoded: "decode market fields",
};

/// One commodity at one station. Station facts remain flat in serialized
/// answers; Rust callers access the named station summary separately.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct MarketRow {
	/// The station. Its `market_at` says when these prices were reported.
	#[serde(flatten)]
	pub station: StationFacts,
	/// Distance from the search center, rounded to hundredths of light-years.
	pub distance_ly: Measurement,
	/// Commodity display name (or symbol if unnamed).
	pub commodity: String,
	/// Credits that the station asks for a ton, or 0 if it does not sell.
	pub buy_price: i32,
	/// Credits that the station pays for a ton.
	pub sell_price: i32,
	/// Tons for sale.
	pub supply: i32,
	/// Tons that the station wants.
	pub demand: i32,
	/// What is known of the station's technology broker. Left out unless the
	/// search asked for a kind of broker.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub technology_broker: Option<BrokerSummary>,
}

/// The typed answer to a market search. A partial answer is not a confirmed
/// negative, even if it contains no rows.
#[derive(Clone, Debug, Serialize)]
pub struct MarketFound {
	/// Offers in the requested order, up to the requested result limit.
	pub rows: Vec<MarketRow>,
	/// Whether the rows are all or the best of those within the radius.
	pub search_complete: bool,
	/// Nothing is missing that is nearer than this distance in light-years.
	pub searched_radius_ly: f64,
}

impl TryFrom<Found> for MarketFound {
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
pub(crate) mod tests {
	use super::*;
	use crate::{BrokerStatus, BrokerType, Pad};
	use serde_json::{Value, json};

	/// An offer as the SQL gives it.
	pub(crate) fn offer(sparse: bool) -> Value {
		let mut row = json!({
			"id": "128016640", "name": "Port", "type": "coriolis",
			"system": {"address": "10477373803", "name": "Sol", "position_ly": [0, -2.25, 3]},
			"distance_ly": 4.50, "arrival_ls": 505.5,
			"body_id": 3, "latitude_deg": 15.5, "longitude_deg": -42,
			"faction": "Example faction", "allegiance": "federation",
			"government": "democracy", "economy": "industrial",
			"economies": ["industrial"], "state": "none",
			"docking_access": null, "pads": {"small": 4, "medium": 4, "large": 8},
			"largest_pad": "large", "services": ["repair"],
			"updated_at": "2026-01-03T12:00:00.1234+00:00",
			"docked_at": "2026-01-02T08:00:00+00:00",
			"market_at": "2026-01-02T00:00:00+00:00",
			"modules_at": null, "ships_at": null,
			"commodity": "Platinum", "buy_price": 0, "sell_price": 900,
			"supply": 0, "demand": 50
		});
		if sparse {
			for (key, value) in row.as_object_mut().unwrap() {
				let given = ["id", "distance_ly", "updated_at", "commodity"];
				if !given.contains(&key.as_str()) && !value.is_i64() {
					*value = Value::Null;
				}
			}
			row["pads"] = json!({"small": null, "medium": null, "large": null});
		}
		row
	}

	fn decode(row: Value) -> Result<MarketRow> {
		Ok(SHAPE.decode(vec![row])?.remove(0))
	}

	#[test]
	fn full_and_sparse_offers_round_trip_without_wire_drift() {
		for sparse in [false, true] {
			let wire = offer(sparse);
			let row = decode(wire.clone()).unwrap();
			assert_eq!(row.station.id.get(), 128_016_640);
			assert_eq!((row.sell_price, row.demand), (900, 50));
			assert_eq!(row.station.largest_pad, (!sparse).then_some(Pad::Large));
			assert_eq!(row.station.market_at.is_none(), sparse);
			assert_eq!(row.technology_broker, None);
			assert_eq!(serde_json::to_value(row).unwrap(), wire);
		}
	}

	#[test]
	fn a_changed_query_is_an_error_and_not_an_empty_answer() {
		for key in ["supply", "buy_price", "id", "market_at"] {
			let mut wire = offer(false);
			let fields = wire.as_object_mut().unwrap();
			let value = fields.remove(key).unwrap();
			fields.insert(format!("{key}_renamed"), value);
			let error = decode(wire).unwrap_err();
			assert!(error.to_string().contains(&format!("missing field {key}")));
			let logged = error.downcast_ref::<&'static str>().copied();
			assert_eq!(logged, Some("market row shape mismatch"));
		}
		let mut wire = offer(false);
		wire["supply"] = json!("50");
		let error = decode(wire).unwrap_err();
		let logged = error.downcast_ref::<&'static str>().copied();
		assert_eq!(logged, Some("decode market fields"));
	}

	#[test]
	fn a_broker_is_written_next_to_the_offer() {
		let mut row = decode(offer(false)).unwrap();
		row.technology_broker = Some(BrokerSummary {
			broker_type: Some(BrokerType::Guardian),
			status: BrokerStatus::Verified,
			observed_at: Some("2026-01-02T00:00:00Z".parse().unwrap()),
			contradicted: false,
			age_hours: Some(36.5),
		});
		let wire = serde_json::to_value(&row).unwrap();
		assert_eq!(
			wire["technology_broker"],
			json!({"type": "guardian", "status": "verified", "contradicted": false,
				"observed_at": "2026-01-02T00:00:00Z", "age_hours": 36.5})
		);
		assert_eq!(serde_json::from_value::<MarketRow>(wire).unwrap(), row);
	}

	/// What the database builds and what callers get are the same JSON, for a
	/// station with every fact and for one with few.
	#[tokio::test]
	#[ignore = "starts an isolated PostgreSQL server"]
	async fn typed_answers_keep_the_json_of_the_database() -> Result<()> {
		let mut server = edd_test_support::IsolatedPostgres::start().await?;
		let database = server.create_database().await?;
		let mut db = database.connect().await?;
		edd_galaxy_store::install(&mut db).await?;
		let at = "2026-01-02T03:04:05.120Z";
		let market = json!({"updateTime": at, "commodities": [{"symbol": "Gold", "name": "Gold",
			"buyPrice": 100, "sellPrice": 90, "supply": 500, "demand": 3}]});
		let system = json!({
			"id64": 10_477_373_803_u64, "name": "Sol", "date": at,
			"coords": {"x": 0.1, "y": -2.25, "z": 3.0},
			"stations": [
				{"id": 1, "name": "Port", "type": "Coriolis Starport", "updateTime": at,
					"primaryEconomy": "Refinery", "economies": {"Refinery": 80.0, "Industrial": 20.0},
					"government": "Democracy", "allegiance": "Federation",
					"controllingFaction": "Red", "distanceToArrival": 505.123,
					"services": ["Dock", "Market"], "latitude": 1.5, "longitude": -42.5,
					"landingPads": {"small": 1, "medium": 2, "large": 3}, "market": market},
				{"id": 2, "name": "Camp", "updateTime": at, "market": market},
			],
		});
		let report = edd_galaxy_model::spansh::read(system.to_string().as_bytes())?;
		let mut writer = edd_galaxy_store::Writer::new(database.connect().await?).await?;
		writer.reports(vec![report]).await?;

		let near = crate::Near::new([0.0; 3], 100.0, 10)?;
		for side in [crate::Side::Buy, crate::Side::Sell] {
			let search = crate::MarketSearch {
				commodity: Some("gold".into()),
				side,
				..crate::MarketSearch::default()
			};
			let mut execution = crate::Execution::ordinary();
			let time = crate::DEFAULT_TIME;
			let (raw, _) =
				crate::market::select(&mut db, &search, &near, time, &mut execution).await?;
			assert_eq!(raw.rows.len(), 2);
			assert!(raw.rows.iter().any(|row| row["largest_pad"].is_null()));
			let typed = crate::find_markets(&mut db, &search, &near, time).await?;
			assert_eq!(serde_json::to_value(typed)?, serde_json::to_value(raw)?);
		}
		drop((db, writer));
		server.stop().await
	}
}
