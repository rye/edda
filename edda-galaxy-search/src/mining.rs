//! Searches that pair a place to collect something with a place to bring it.
use crate::{
	BodyOrder, BodySearch, Found, MarketSearch, MaterialFilter, Near, Side, SignalFilter,
	StationSearch, Trader, find_bodies, find_markets, find_stations, refuse,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
	collections::HashMap,
	time::{Duration, Instant},
};

/// Hotspots of a mineral, and where to sell it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct HotspotSearch {
	/// For example platinum, painite, `low_temperature_diamond` or tritium.
	pub mineral: String,
	/// Fewest hotspots of it in the rings of one body.
	pub min_count: Option<i16>,
	/// Any of these ring classes: icy, metallic, `metal_rich` or rocky.
	pub ring_classes: Vec<String>,
	/// Any of these reserve levels, for example pristine.
	pub reserves: Vec<String>,
	/// Farthest from the arrival star in light-seconds.
	pub max_arrival_ls: Option<f32>,
	/// Least demand of the market in tons.
	pub min_demand: i32,
	/// The market was reported within so many hours.
	pub max_market_age_hours: Option<i32>,
	/// What the station that buys it must be like.
	pub station: StationSearch,
}

/// The nearest hotspots, and the best prices within the same radius.
#[derive(Clone, Debug, Serialize)]
pub struct Hotspots {
	pub hotspots: Found,
	pub markets: Found,
}

/// Finds hotspots of a mineral and the best places to sell it.
///
/// # Errors
/// Returns [`crate::Refused`] if the request makes no sense, and other errors if
/// the database fails.
pub async fn find_hotspots(
	db: &mut PgConnection,
	search: &HotspotSearch,
	near: &Near,
	time: Duration,
) -> Result<Hotspots> {
	let start = Instant::now();
	let bodies = BodySearch {
		signals: vec![SignalFilter {
			name: search.mineral.clone(),
			min_count: search.min_count,
			include_unconfirmed: false,
		}],
		ring_classes: search.ring_classes.clone(),
		reserves: search.reserves.clone(),
		max_arrival_ls: search.max_arrival_ls,
		..BodySearch::default()
	};
	let markets = MarketSearch {
		commodity: Some(search.mineral.clone()),
		side: Side::Sell,
		min_quantity: Some(search.min_demand.max(1)),
		max_market_age_hours: search.max_market_age_hours,
		station: search.station.clone(),
		..MarketSearch::default()
	};
	let hotspots = find_bodies(db, &bodies, near, time / 2).await?;
	let left = time.saturating_sub(start.elapsed());
	let markets = find_markets(db, &markets, near, left).await?;
	Ok(Hotspots { hotspots, markets })
}

/// Bodies to collect raw materials on, each with the nearest trader for them.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct MaterialSearch {
	/// Every one of these raw materials. The first one decides the order.
	pub materials: Vec<MaterialFilter>,
	pub max_gravity_g: Option<f32>,
	/// Farthest from the arrival star in light-seconds.
	pub max_arrival_ls: Option<f32>,
	/// Whether there is volcanism, which makes sites with more to collect.
	pub volcanic: Option<bool>,
	/// Farthest from a body to its trader in light-years.
	pub max_trader_ly: f64,
	/// What the station with the trader must be like.
	pub station: StationSearch,
}

impl Default for MaterialSearch {
	fn default() -> Self {
		Self {
			materials: Vec::new(),
			max_gravity_g: None,
			max_arrival_ls: None,
			volcanic: None,
			max_trader_ly: 100.0,
			station: StationSearch::default(),
		}
	}
}

/// Finds the bodies with the most of a raw material, and for each the nearest
/// trader that exchanges raw materials.
///
/// # Errors
/// Returns [`crate::Refused`] if the request makes no sense, and other errors if
/// the database fails.
pub async fn find_materials(
	db: &mut PgConnection,
	search: &MaterialSearch,
	near: &Near,
	time: Duration,
) -> Result<Found> {
	let start = Instant::now();
	ensure!(
		(0.0..=1000.0).contains(&search.max_trader_ly),
		refuse("the trader must be within 0 to 1000 light-years")
	);
	let bodies = BodySearch {
		landable: Some(true),
		materials: search.materials.clone(),
		max_gravity_g: search.max_gravity_g,
		max_arrival_ls: search.max_arrival_ls,
		volcanic: search.volcanic,
		order: BodyOrder::Material,
		..BodySearch::default()
	};
	let mut found = find_bodies(db, &bodies, near, time * 3 / 4).await?;
	let stations = StationSearch {
		material_trader: Some(Trader::Raw),
		..search.station.clone()
	};
	let mut traders: HashMap<String, Value> = HashMap::new();
	for row in &mut found.rows {
		let system = &row["system"];
		let address = system["address"].as_str().unwrap_or_default().to_owned();
		if !traders.contains_key(&address) {
			let at = |axis: usize| system["position_ly"][axis].as_f64().unwrap_or_default();
			let around = Near {
				center: [at(0), at(1), at(2)],
				radius_ly: search.max_trader_ly,
				limit: 1,
			};
			let left = time.saturating_sub(start.elapsed());
			let trader = find_stations(db, &stations, &around, left).await?;
			traders.insert(
				address.clone(),
				json!({
					"station": trader.rows.into_iter().next(),
					"search_complete": trader.search_complete,
				}),
			);
		}
		row["raw_material_trader"] = traders[&address].clone();
	}
	Ok(found)
}
