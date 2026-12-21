//! Searches that pair a place to collect something with a place to bring it.
use crate::{
	BodyOrder, BodySearch, Found, MarketSearch, MaterialFilter, Near, Side, SignalFilter,
	StationSearch, Trader, body::material, farming, find_bodies, find_markets, find_stations,
	place::locate, refuse,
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
	/// Rank the bodies for farming the first material: by how it is collected
	/// there, with the farms that players documented in `documented_farms`.
	#[serde(skip_serializing_if = "std::ops::Not::not")]
	pub farming: bool,
	/// With `farming`: `rank` (the default) or `distance`.
	#[serde(skip_serializing_if = "FarmingOrder::is_rank")]
	pub farming_order: FarmingOrder,
}

/// The order of bodies to farm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum FarmingOrder {
	/// Selenium uses geological evidence and estimated pool share. Other
	/// raw materials use surface abundance. Distance breaks ties.
	#[default]
	Rank,
	/// Nearest first.
	Distance,
}

impl FarmingOrder {
	#[allow(clippy::trivially_copy_pass_by_ref)]
	fn is_rank(&self) -> bool {
		*self == Self::Rank
	}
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
			farming: false,
			farming_order: FarmingOrder::Rank,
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
	ensure!(
		!search.farming,
		refuse("plain material search requires farming: false")
	);
	ensure!(
		search.farming_order == FarmingOrder::Rank,
		refuse("farming_order distance requires farming: true")
	);
	collect(db, search, BodyOrder::Material, near, time).await
}

async fn collect(
	db: &mut PgConnection,
	search: &MaterialSearch,
	order: BodyOrder,
	near: &Near,
	time: Duration,
) -> Result<Found> {
	let start = Instant::now();
	ensure!(
		(0.0..=1000.0).contains(&search.max_trader_ly),
		refuse("the trader must be within 0 to 1000 light-years")
	);
	let mut bodies = BodySearch {
		landable: Some(true),
		materials: search.materials.clone(),
		max_gravity_g: search.max_gravity_g,
		max_arrival_ls: search.max_arrival_ls,
		volcanic: search.volcanic,
		order,
		..BodySearch::default()
	};
	// A reported zero is not evidence that the material can be collected.
	if search.farming
		&& let Some(first) = bodies.materials.first_mut()
	{
		first.min_percent = first.min_percent.max(f32::MIN_POSITIVE);
	}
	let mut found =
		crate::body::find_ordered(db, &bodies, near, time * 3 / 4, search.farming).await?;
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

/// Bodies to farm a raw material on, and the farms that players documented.
#[derive(Clone, Debug, Serialize)]
pub struct Farms {
	/// Catalog candidates: bodies with the material, each with `farming`.
	#[serde(flatten)]
	pub candidates: Found,
	pub material: &'static str,
	/// How the candidates are ordered, in words.
	pub ranking: &'static str,
	/// How the material is collected on candidates, with sources, if known.
	pub method: Option<&'static farming::Pool>,
	/// Places that players reported, within the radius or not located.
	pub documented_farms: Vec<Value>,
	/// False if time ran out while locating the documented farms.
	pub farm_lookup_complete: bool,
}

/// Either answer of the `materials` search.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum Materials {
	Bodies(Found),
	Farms(Box<Farms>),
}

/// Answers the `materials` search, for farming if it asks.
///
/// # Errors
/// As [`find_materials`] and [`find_material_farms`].
pub async fn search_materials(
	db: &mut PgConnection,
	search: &MaterialSearch,
	near: &Near,
	time: Duration,
) -> Result<Materials> {
	Ok(if search.farming {
		Materials::Farms(Box::new(find_material_farms(db, search, near, time).await?))
	} else {
		Materials::Bodies(find_materials(db, search, near, time).await?)
	})
}

/// Ranks bodies for farming the first material, and lists the farms that
/// players documented within the radius. The order of the candidates is
/// explained in each row's `farming.reasons`. Ranking precedes the result limit.
///
/// # Errors
/// Returns [`crate::Refused`] if the request makes no sense, and other errors if
/// the database fails.
pub async fn find_material_farms(
	db: &mut PgConnection,
	search: &MaterialSearch,
	near: &Near,
	time: Duration,
) -> Result<Farms> {
	ensure!(
		search.farming,
		refuse("material farm search requires farming: true")
	);
	let first = search
		.materials
		.first()
		.ok_or_else(|| refuse("farming needs a raw material in materials"))?;
	let name = material(&first.name)?;
	let by_distance = search.farming_order == FarmingOrder::Distance;
	let order = if by_distance {
		BodyOrder::Distance
	} else {
		BodyOrder::Material
	};
	let pool = farming::pool_of(name);
	let start = Instant::now();
	let mut candidates = collect(db, search, order, near, time).await?;
	for row in &mut candidates.rows {
		row["farming"] = farming::assess(row, name, pool);
	}
	let mut documented_farms = Vec::new();
	let mut farm_lookup_complete = true;
	for farm in farming::farms_of(name) {
		let remaining = time.saturating_sub(start.elapsed());
		let Ok(place) = tokio::time::timeout(remaining, locate(db, farm.system)).await else {
			farm_lookup_complete = false;
			break;
		};
		let place = place?;
		let distance = place.map(|place| {
			let [x, y, z] = place.position_ly;
			let [cx, cy, cz] = near.center;
			((x - cx).powi(2) + (y - cy).powi(2) + (z - cz).powi(2)).sqrt()
		});
		if distance.is_some_and(|distance| distance > near.radius_ly) {
			continue;
		}
		documented_farms.push(json!({
			"evidence": "documented_farm",
			"verified_by_eddington": false,
			"system_address": place.map(|place| place.address.to_string()),
			"position_ly": place.map(|place| place.position_ly),
			"distance_ly": distance.map(|distance| (distance * 100.0).round() / 100.0),
			"farm": farm,
		}));
	}
	documented_farms.sort_by(|a, b| {
		let at = |row: &Value| row["distance_ly"].as_f64().unwrap_or(f64::INFINITY);
		at(a).total_cmp(&at(b))
	});
	Ok(Farms {
		candidates,
		material: name,
		ranking: farming::ranking(pool, by_distance),
		method: pool,
		documented_farms,
		farm_lookup_complete,
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The filter shared by the dashboard and MCP survives serialization.
	#[test]
	fn farming_filter_round_trips() {
		let sent = json!({
			"center": [1.0, 2.0, 3.0], "radius_ly": 60, "limit": 20,
			"filter": {"materials": [{"name": "selenium"}], "farming": true, "farming_order": "distance"}
		});
		let read: crate::Around<MaterialSearch> =
			serde_json::from_value(sent).expect("a farming search");
		assert!(read.filter.farming);
		assert_eq!(read.filter.farming_order, FarmingOrder::Distance);
		let again: crate::Around<MaterialSearch> =
			serde_json::from_value(serde_json::to_value(&read).expect("json")).expect("again");
		assert_eq!(again, read);
	}

	#[test]
	fn plain_requests_are_unchanged() {
		let plain = serde_json::to_value(MaterialSearch::default()).expect("json");
		assert!(plain.get("farming").is_none());
		assert!(plain.get("farming_order").is_none());
	}
}
