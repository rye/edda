//! Searches that pair a place to collect something with a place to bring it.
use crate::{
	BodyOrder, BodySearch, Found, MarketFound, MarketSearch, MaterialFilter, Near, Place,
	SearchError, Side, SignalFilter, StationSearch, Trader,
	body::material,
	farming, find_bodies, find_markets, find_stations, measure,
	place::locate,
	refuse, refuse_unless,
	rings::{self, SellCoverage},
};
use anyhow::Result;
use edd_galaxy_model::address::SystemAddress;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
	collections::{HashMap, hash_map::Entry},
	time::{Duration, Instant},
};

/// Hotspots of a mineral, and where to sell it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct HotspotSearch {
	/// For example platinum, painite, `low_temperature_diamond` or tritium.
	pub mineral: String,
	/// Fewest hotspots of it in one single ring.
	pub min_count: Option<i16>,
	/// Any of these ring classes: icy, metallic, `metal_rich` or rocky.
	pub ring_classes: Vec<String>,
	/// Any of these reserve levels, for example pristine.
	pub reserves: Vec<String>,
	/// Farthest from the arrival star in light-seconds.
	pub max_arrival_ls: Option<f32>,
	/// Least demand of the market in tons, 1 if left out.
	pub min_demand: i32,
	/// The market was reported within so many hours.
	pub max_market_age_hours: Option<i32>,
	/// What the station that buys it must be like.
	pub station: StationSearch,
	/// Light-years, 0 to 1000. With it the answer has one list, the rings with the most
	/// hotspots of the mineral, and for each the best place to sell it within this
	/// distance of its system.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub sell_radius_ly: Option<f64>,
}

/// The answer of [`find_hotspots`]: the nearest hotspots, and the best prices within the
/// same radius.
///
/// The two lists come from two searches, each with its own completeness.
#[derive(Clone, Debug, Serialize)]
pub struct Hotspots {
	/// Bodies with hotspots of the mineral in a ring, nearest first. The rows are those
	/// of [`find_bodies`].
	pub hotspots: Found,
	/// Stations that buy the mineral, the highest price first.
	pub markets: MarketFound,
}

/// The answer of [`find_hotspot_rings`]: rings with hotspots of a mineral, each with the
/// best place to sell it.
#[derive(Clone, Debug, Serialize)]
pub struct HotspotRings {
	/// One JSON object for each ring, in the order of [`HotspotRings::ranking`], at most as
	/// many as the limit:
	///
	/// - `system` with `address`, `name` and `position_ly`, then `distance_ly`, `body_id`,
	///   `body_name`, `arrival_ls` and `reserve`
	/// - `ring` with `ordinal`, `name`, `class` and `signals_at`
	/// - `hotspot_count` of the mineral, `other_hotspots` with the `name` and `count` of
	///   each other mineral, and their sum `other_hotspot_count`
	/// - `body_signals_at` and `scanned_at`
	/// - `sell`: the best place to sell it near this system. `status` is `found`,
	///   `no_sell_in_range`, `partial` or `timeout`, as [`SellCoverage`] explains.
	///   `search_complete` and `searched_radius_ly` are about this buyer. `best` is null
	///   or has `station`, `sell_price`, `demand`, `distance_ly` from the system of the
	///   ring, `market_at`, `age_hours` and `technology_broker`.
	pub rings: Vec<Value>,
	/// Whether the rings are the best within the radius.
	pub search_complete: bool,
	/// How far from the center all rings were looked at, in light-years. A better one can
	/// be farther away.
	pub searched_radius_ly: f64,
	/// How the rings are ordered, in words.
	pub ranking: &'static str,
	/// How far from each system a buyer was looked for, as the request asked.
	pub sell_radius_ly: f64,
	/// For how many systems the search for a buyer was complete.
	pub sell_coverage: SellCoverage,
}

/// Either answer of the `hotspots` search.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum HotspotAnswer {
	/// Without [`HotspotSearch::sell_radius_ly`]: hotspots and markets in two lists.
	Lists(Hotspots),
	/// With [`HotspotSearch::sell_radius_ly`]: rings, each with the best place to sell
	/// near it.
	Rings(HotspotRings),
}

/// Finds hotspots of a mineral in rings, and where to sell it.
///
/// With [`HotspotSearch::sell_radius_ly`] the answer is that of [`find_hotspot_rings`],
/// otherwise that of [`find_hotspots`].
///
/// # Errors
/// As [`find_hotspots`] and [`find_hotspot_rings`].
pub async fn search_hotspots(
	db: &mut PgConnection,
	search: &HotspotSearch,
	near: &Near,
	time: Duration,
) -> Result<HotspotAnswer, SearchError> {
	Ok(if search.sell_radius_ly.is_some() {
		HotspotAnswer::Rings(find_hotspot_rings(db, search, near, time).await?)
	} else {
		HotspotAnswer::Lists(find_hotspots(db, search, near, time).await?)
	})
}

/// The body search of both ways to answer hotspots.
fn hotspot_bodies(search: &HotspotSearch) -> BodySearch {
	BodySearch {
		signals: vec![SignalFilter {
			name: search.mineral.clone(),
			min_count: search.min_count,
			include_unconfirmed: false,
		}],
		ring_classes: search.ring_classes.clone(),
		reserves: search.reserves.clone(),
		max_arrival_ls: search.max_arrival_ls,
		..BodySearch::default()
	}
}

/// The sell-side market search of both ways to answer hotspots.
fn hotspot_markets(search: &HotspotSearch) -> MarketSearch {
	MarketSearch {
		commodity: Some(search.mineral.clone()),
		side: Side::Sell,
		min_quantity: Some(search.min_demand.max(1)),
		max_market_age_hours: search.max_market_age_hours,
		station: search.station.clone(),
		..MarketSearch::default()
	}
}

/// Finds hotspots of a mineral and the best places to sell it.
///
/// Use [`search_hotspots`] for a request that may have
/// [`HotspotSearch::sell_radius_ly`].
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, for example for an
/// unknown mineral, or if it has a `sell_radius_ly`. Returns [`SearchError::Execution`] if
/// the database fails.
pub async fn find_hotspots(
	db: &mut PgConnection,
	search: &HotspotSearch,
	near: &Near,
	time: Duration,
) -> Result<Hotspots, SearchError> {
	refuse_unless!(
		search.sell_radius_ly.is_none(),
		"sell_radius_ly asks for rings, which search_hotspots answers"
	);
	let start = Instant::now();
	let bodies = hotspot_bodies(search);
	let markets = hotspot_markets(search);
	let hotspots = find_bodies(
		db,
		&crate::ResolvedBodySearch::include_all(&bodies)?,
		near,
		time / 2,
	)
	.await?;
	let left = time.saturating_sub(start.elapsed());
	let markets = find_markets(db, &markets, near, left).await?;
	Ok(Hotspots { hotspots, markets })
}

/// Finds the rings with the most hotspots of a mineral, and for each the best place to
/// sell it.
///
/// The order is that of [`HotspotRings::ranking`]. A buyer can be as far as
/// [`HotspotSearch::sell_radius_ly`] from the system of the ring. Each system is searched
/// for one at most once, in the order of the rings. `sell.status` of a row says how that
/// went, in the words of [`SellCoverage`].
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, for example for an
/// unknown mineral, or if it has no `sell_radius_ly`. Returns [`SearchError::Execution`]
/// if the database fails.
pub async fn find_hotspot_rings(
	db: &mut PgConnection,
	search: &HotspotSearch,
	near: &Near,
	time: Duration,
) -> Result<HotspotRings, SearchError> {
	let sell_radius = search
		.sell_radius_ly
		.ok_or_else(|| refuse("rings need sell_radius_ly"))?;
	refuse_unless!(
		(0.0..=1000.0).contains(&sell_radius),
		"sell_radius_ly must be 0 to 1000 light-years"
	);
	let start = Instant::now();
	let bodies = hotspot_bodies(search);
	let found = crate::body::find_by_best_ring(db, &bodies, near, time / 2).await?;
	let wanted = rings::Wanted {
		mineral: &search.mineral,
		min_count: search.min_count,
		ring_classes: &search.ring_classes,
	};
	let mut found_rings = rings::rings(&found.rows, &wanted, near.limit)?;
	let markets = hotspot_markets(search);
	// One search for a buyer for each system, in the order of its best ring.
	let mut systems: Vec<Place> = Vec::new();
	for ring in &found_rings {
		if !systems
			.iter()
			.any(|system| system.address == ring.system.address)
		{
			systems.push(ring.system);
		}
	}
	let mut sells: HashMap<SystemAddress, Value> = HashMap::new();
	let mut coverage = SellCoverage::new();
	let now = chrono::Utc::now();
	for (done, system) in systems.iter().enumerate() {
		let left = time.saturating_sub(start.elapsed());
		let markets = if left < crate::near::MIN_SHELL_TIME {
			measure::skipped();
			None
		} else {
			// A market search can split its time between two strategies.
			// Give the best remaining system a chance to finish a shell.
			let share = left / u32::try_from(systems.len() - done).unwrap_or(u32::MAX);
			let share = share.max(2 * crate::near::MIN_SHELL_TIME).min(left);
			let around = Near {
				center: system.position_ly,
				radius_ly: sell_radius,
				limit: 1,
			};
			Some(find_markets(db, &markets, &around, share).await?)
		};
		let (status, sell) = rings::best_sell(markets.as_ref(), now);
		coverage.count(status);
		sells.insert(system.address, sell);
	}
	for ring in &mut found_rings {
		ring.row["sell"] = sells
			.get(&ring.system.address)
			.cloned()
			.unwrap_or(Value::Null);
	}
	Ok(HotspotRings {
		rings: found_rings.into_iter().map(|ring| ring.row).collect(),
		search_complete: found.search_complete,
		searched_radius_ly: found.searched_radius_ly,
		ranking: rings::RANKING,
		sell_radius_ly: sell_radius,
		sell_coverage: coverage,
	})
}

/// Bodies to collect raw materials on, each with the nearest trader for them.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct MaterialSearch {
	/// Every one of these raw materials. The first one decides the order.
	pub materials: Vec<MaterialFilter>,
	/// Highest surface gravity in g, where Earth has 1.
	pub max_gravity_g: Option<f32>,
	/// Farthest from the arrival star in light-seconds.
	pub max_arrival_ls: Option<f32>,
	/// Whether there is volcanism of any kind.
	pub volcanic: Option<bool>,
	/// Farthest from a body to its trader in light-years, 0 to 1000, 100 if left out.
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
	/// The best to collect the material first. For selenium these are bodies with
	/// geological sites where few other materials drop, and for the others those with the
	/// largest share of the surface.
	#[default]
	Rank,
	/// Nearest first.
	Distance,
}

impl FarmingOrder {
	#[expect(
		clippy::trivially_copy_pass_by_ref,
		reason = "`skip_serializing_if` passes the field by reference"
	)]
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
/// Use [`search_materials`] for a request that may have [`MaterialSearch::farming`].
///
/// Only landable bodies are in the answer. The rows are those of [`find_bodies`], and each
/// has a `raw_material_trader`. Its `station` is a [`StationRow`](crate::StationRow), or
/// null if none was found within [`MaterialSearch::max_trader_ly`]. Its `search_complete`
/// is false if the time was up before the whole distance was searched.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, for example without a
/// material, or if it asks for farming. Returns [`SearchError::Execution`] if the database
/// fails.
pub async fn find_materials(
	db: &mut PgConnection,
	search: &MaterialSearch,
	near: &Near,
	time: Duration,
) -> Result<Found, SearchError> {
	refuse_unless!(
		!search.farming,
		"plain material search requires farming: false"
	);
	refuse_unless!(
		search.farming_order == FarmingOrder::Rank,
		"farming_order distance requires farming: true"
	);
	Ok(collect(db, search, BodyOrder::Material, near, time).await?)
}

async fn collect(
	db: &mut PgConnection,
	search: &MaterialSearch,
	order: BodyOrder,
	near: &Near,
	time: Duration,
) -> Result<Found> {
	let start = Instant::now();
	refuse_unless!(
		(0.0..=1000.0).contains(&search.max_trader_ly),
		"the trader must be within 0 to 1000 light-years"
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
	let mut found = crate::body::find_ordered(
		db,
		&crate::ResolvedBodySearch::include_all(&bodies)?,
		near,
		time * 3 / 4,
		search.farming,
		&mut crate::Execution::ordinary(),
	)
	.await?;
	let stations = StationSearch {
		material_trader: Some(Trader::Raw),
		..search.station.clone()
	};
	let mut traders: HashMap<SystemAddress, Value> = HashMap::new();
	for row in &mut found.rows {
		let system = Place::of_row(&row["system"])?;
		let trader = match traders.entry(system.address) {
			Entry::Occupied(known) => known.into_mut(),
			Entry::Vacant(unknown) => {
				let around = Near {
					center: system.position_ly,
					radius_ly: search.max_trader_ly,
					limit: 1,
				};
				let left = time.saturating_sub(start.elapsed());
				let trader = find_stations(db, &stations, &around, left).await?;
				unknown.insert(json!({
					"station": trader.rows.into_iter().next(),
					"search_complete": trader.search_complete,
				}))
			}
		};
		row["raw_material_trader"] = trader.clone();
	}
	Ok(found)
}

/// A farm that a player documented, and where its system is.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DocumentedFarm {
	/// Always `documented_farm`. For the bodies in [`Farms::candidates`] it is
	/// `catalog_candidate`.
	pub evidence: &'static str,
	/// What the player reported.
	pub farm: &'static farming::Farm,
	/// Always false: nobody checks these reports in the game.
	pub verified_by_eddington: bool,
	/// The address of the system as a decimal string. This and the next two are `None` if
	/// the catalog does not have the system.
	pub system_address: Option<String>,
	/// Light-years from Sol as `[x, y, z]`.
	pub position_ly: Option<[f64; 3]>,
	/// Light-years from the center of the search, rounded to hundredths.
	pub distance_ly: Option<f64>,
}

/// Bodies to farm a raw material on, and the farms that players documented.
#[derive(Clone, Debug, Serialize)]
pub struct Farms {
	/// Bodies with the material. [`find_material_farms`] explains the rows.
	#[serde(flatten)]
	pub candidates: Found,
	/// The first material of the request, by its name in the catalog.
	pub material: &'static str,
	/// How the candidates are ordered, in words.
	pub ranking: &'static str,
	/// How the material is collected on candidates, with sources, if known.
	pub method: Option<&'static farming::Pool>,
	/// Places that players reported within the radius, the nearest first. Those that the
	/// catalog does not have come last.
	pub documented_farms: Vec<DocumentedFarm>,
	/// False if time ran out while locating the documented farms.
	pub farm_lookup_complete: bool,
}

/// Either answer of the `materials` search.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum Materials {
	/// Without [`MaterialSearch::farming`]: bodies, the most of the first material first.
	Bodies(Found),
	/// With [`MaterialSearch::farming`]: bodies ranked for farming, and documented farms.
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
) -> Result<Materials, SearchError> {
	Ok(if search.farming {
		Materials::Farms(Box::new(find_material_farms(db, search, near, time).await?))
	} else {
		Materials::Bodies(find_materials(db, search, near, time).await?)
	})
}

/// Ranks bodies for farming the first material, and lists the farms that players
/// documented within the radius.
///
/// So far, this crate knows documented farms and a method to collect only for selenium.
/// [`Farms::ranking`] says how the bodies are ordered.
///
/// The rows of [`Farms::candidates`] are those of [`find_materials`], and each has
/// `farming`:
///
/// - `method`: what to `collect` and `at` which kind of site. It is null unless a method
///   is known and somebody reported such a site there.
/// - `evidence`: always `catalog_candidate`
/// - `geological_sites`: `reported`, `none_reported` or `unknown`, and
///   `geological_signals`, their number
/// - `surface_percent`: the share of the material on the surface
/// - `pool_share_percent`: the estimated share among everything that drops there, see
///   [`Pool`](farming::Pool), and `competing_materials`, the others with their `name` and
///   `surface_percent`. Both are null if they cannot be estimated.
/// - `reasons`: the same as sentences for people
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, for example without a
/// material, or if it does not ask for farming. Returns [`SearchError::Execution`] if the
/// database fails.
pub async fn find_material_farms(
	db: &mut PgConnection,
	search: &MaterialSearch,
	near: &Near,
	time: Duration,
) -> Result<Farms, SearchError> {
	refuse_unless!(
		search.farming,
		"material farm search requires farming: true"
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
			measure::skipped();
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
		documented_farms.push(DocumentedFarm {
			evidence: "documented_farm",
			farm,
			verified_by_eddington: false,
			system_address: place.map(|place| place.address.to_string()),
			position_ly: place.map(|place| place.position_ly),
			distance_ly: distance.map(|distance| (distance * 100.0).round() / 100.0),
		});
	}
	documented_farms.sort_by(|a, b| {
		let at = |farm: &DocumentedFarm| farm.distance_ly.unwrap_or(f64::INFINITY);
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
	fn hotspots_ask_for_rings_only_with_a_sell_radius() {
		let plain = serde_json::to_value(HotspotSearch::default()).expect("json");
		assert!(plain.get("sell_radius_ly").is_none());
		let sent = json!({"filter": {"mineral": "platinum", "min_count": 2,
			"ring_classes": ["metallic"], "reserves": ["pristine"], "max_arrival_ls": 5000,
			"min_demand": 100, "sell_radius_ly": 40}});
		let read: crate::Around<HotspotSearch> =
			serde_json::from_value(sent).expect("a ring search");
		assert_eq!(read.filter.sell_radius_ly, Some(40.0));
		let again: crate::Around<HotspotSearch> =
			serde_json::from_value(serde_json::to_value(&read).expect("json")).expect("again");
		assert_eq!(again, read);
		// The sell search is the sell side of the markets search.
		let markets = hotspot_markets(&read.filter);
		assert_eq!(markets.side, Side::Sell);
		assert_eq!(markets.min_quantity, Some(100));
		assert_eq!(markets.commodity.as_deref(), Some("platinum"));
	}

	#[test]
	fn plain_requests_are_unchanged() {
		let plain = serde_json::to_value(MaterialSearch::default()).expect("json");
		assert!(plain.get("farming").is_none());
		assert!(plain.get("farming_order").is_none());
	}
}
