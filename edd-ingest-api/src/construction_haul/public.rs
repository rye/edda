//! Public market reports near a construction depot, from the typed galaxy
//! tables. They stay separate from the commander's own snapshots: each
//! candidate names its source and its own observation time.
use super::{Assessed, Depot, Limits, Market, Outcome, Requirement, Source};
use crate::database::{Connection, GalaxyReader};
use chrono::{DateTime, FixedOffset, Utc};
use edd_domain::query::LandingPad;
use edd_galaxy_search::{
	self as search, MarketOrder, MarketSearch, Near, Pad, Refused, Side, StationRead, StationSearch,
};
use serde_json::{Value, json};
use std::{
	collections::{BTreeMap, BTreeSet},
	time::Duration,
};
use tokio::time::{Instant, timeout};

/// Requirements searched, largest remaining first. The rest are reported as
/// not searched.
pub(crate) const MAX_COMMODITIES: usize = 16;
/// Distinct public stations considered, nearest first.
pub(crate) const MAX_STATIONS: usize = 64;
/// All public reads of one request: connection, readiness, depot position,
/// dock checks and searches. It leaves room within the MCP bridge's deadline.
const BUDGET: Duration = Duration::from_secs(5);
/// How long one commodity search may walk outward before answering.
const SEARCH_TIME: Duration = Duration::from_millis(1500);
const DEFAULT_RADIUS_LY: f64 = 50.0;
/// Rows of each commodity search for a haul.
pub(crate) const HAUL_ROWS: usize = 10;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Options {
	pub(crate) radius_ly: f64,
	pub(crate) min_pad: Option<LandingPad>,
	pub(crate) max_arrival_ls: Option<f64>,
	/// Nearest rows of each commodity search, 1 to 10.
	pub(crate) rows: usize,
}

impl Options {
	pub(crate) fn new(
		radius_ly: Option<f64>,
		min_pad: Option<LandingPad>,
		max_arrival_ls: Option<f64>,
		rows: usize,
	) -> Self {
		Self {
			radius_ly: radius_ly.unwrap_or(DEFAULT_RADIUS_LY),
			min_pad,
			max_arrival_ls,
			rows,
		}
	}

	fn filters_docking(self) -> bool {
		self.min_pad.is_some() || self.max_arrival_ls.is_some()
	}
}

/// What the public reads found out, apart from the stations themselves.
#[derive(Debug)]
pub(crate) struct Context {
	options: Options,
	/// `searched`, `not_needed`, `unavailable` or `depot_position_unknown`.
	status: &'static str,
	reason: Option<&'static str>,
	center: Value,
	/// By requirement: `complete` or why the search is incomplete.
	coverage: BTreeMap<String, &'static str>,
	stations_truncated: bool,
}

impl Context {
	pub(crate) fn new(options: Options) -> Self {
		Self {
			options,
			status: "searched",
			reason: None,
			center: Value::Null,
			coverage: BTreeMap::new(),
			stations_truncated: false,
		}
	}

	pub(crate) fn not_needed(options: Options) -> Self {
		Self {
			status: "not_needed",
			..Self::new(options)
		}
	}

	fn unavailable(mut self, reason: &'static str) -> Self {
		self.status = "unavailable";
		self.reason = Some(reason);
		self
	}

	/// Why public evidence for one requirement is incomplete, if it is.
	fn gap(&self, requirement: &str) -> Option<&'static str> {
		match self.status {
			"searched" => match self.coverage.get(requirement) {
				Some(&"complete") => None,
				Some(reason) => Some(reason),
				None => Some("public_search_not_run"),
			},
			"depot_position_unknown" => Some("depot_position_unknown"),
			_ => Some(self.reason.unwrap_or("public_unavailable")),
		}
	}

	pub(crate) fn render(&self) -> Value {
		let searched = self
			.coverage
			.values()
			.filter(|state| **state != "public_search_not_run")
			.count();
		json!({
			"status": self.status,
			"reason": self.reason,
			"center": self.center,
			"radius_ly": self.options.radius_ly,
			"min_pad": self.options.min_pad,
			"max_arrival_ls": self.options.max_arrival_ls,
			"rows_per_commodity": self.options.rows,
			"include_carriers": false,
			"commodities_attempted": searched,
			"coverage": self.coverage,
			"stations_truncated": self.stations_truncated,
			"budget_ms": BUDGET.as_millis(),
		})
	}
}

/// A public station with the requirements it reports in stock.
#[derive(Debug)]
pub(crate) struct Station {
	pub(super) market_id: u64,
	facts: Value,
	observed_at: Option<String>,
	distance_ly: f64,
	prices: BTreeMap<String, u64>,
}

impl Station {
	pub(super) fn time(&self) -> Option<DateTime<FixedOffset>> {
		let value = self.observed_at.as_deref()?;
		(value.len() <= 64)
			.then(|| DateTime::parse_from_rfc3339(value).ok())
			.flatten()
	}

	pub(super) fn render(&self, age_seconds: Option<i64>) -> Value {
		let mut out = self.facts.clone();
		out["source"] = json!("public_market");
		out["market_id"] = json!(self.market_id.to_string());
		out["observed_at"] = json!(self.observed_at);
		out["age_seconds"] = json!(age_seconds);
		out["buy_prices"] = json!(self.prices);
		out
	}
}

/// The typed buy-side search for one requirement, with the ship's filters.
/// Carriers move, so they never count.
pub(crate) fn market_search(commodity: &str, options: Options, limits: Limits) -> MarketSearch {
	#[expect(
		clippy::cast_possible_truncation,
		reason = "the validated arrival distance is at most one million light-seconds"
	)]
	let max_arrival_ls = options.max_arrival_ls.map(|distance| distance as f32);
	MarketSearch {
		commodity: Some(commodity.to_owned()),
		side: Side::Buy,
		min_quantity: Some(1),
		// A coarse bound for the database; the exact age is checked here.
		max_market_age_hours: i32::try_from(limits.max_market_age_seconds.div_ceil(3600)).ok(),
		order: MarketOrder::Distance,
		station: StationSearch {
			min_pad: options.min_pad.map(pad),
			max_arrival_ls,
			include_carriers: false,
			..StationSearch::default()
		},
		..MarketSearch::default()
	}
}

fn pad(pad: LandingPad) -> Pad {
	match pad {
		LandingPad::Small => Pad::Small,
		LandingPad::Medium => Pad::Medium,
		LandingPad::Large => Pad::Large,
	}
}

fn pad_rank(name: &str) -> Option<u8> {
	match name {
		"small" => Some(1),
		"medium" => Some(2),
		"large" => Some(3),
		_ => None,
	}
}

/// Whether the stated ship can use a station, from its public facts. An
/// unknown pad or distance satisfies no filter.
pub(crate) fn dock_check(station: Option<&Value>, options: Options) -> Option<&'static str> {
	let Some(station) = station else {
		return Some("dock_unverified");
	};
	if let Some(needed) = options.min_pad {
		let needed = match needed {
			LandingPad::Small => 1,
			LandingPad::Medium => 2,
			LandingPad::Large => 3,
		};
		match station["largest_pad"].as_str().and_then(pad_rank) {
			None => return Some("pad_unknown"),
			Some(largest) if largest < needed => return Some("pad_too_small"),
			Some(_) => {}
		}
	}
	if let Some(farthest) = options.max_arrival_ls {
		match station["arrival_ls"].as_f64() {
			None => return Some("arrival_unknown"),
			Some(distance) if distance > farthest => return Some("arrival_too_far"),
			Some(_) => {}
		}
	}
	None
}

fn positive(value: &Value) -> Option<u64> {
	value.as_u64().filter(|value| *value > 0)
}

/// Groups search rows by station, nearest first. A requirement reported twice
/// by one station is ambiguous and counts as no stock.
fn stations(rows: Vec<(String, Value)>) -> (Vec<Market>, BTreeSet<String>) {
	let mut by_id: BTreeMap<u64, (Station, BTreeMap<String, u64>)> = BTreeMap::new();
	for (requirement, row) in rows {
		let Some(market_id) = row["id"]
			.as_str()
			.and_then(|id| id.parse::<u64>().ok().filter(|v| v.to_string() == id))
		else {
			continue;
		};
		let (Some(units), Some(price)) = (positive(&row["supply"]), positive(&row["buy_price"]))
		else {
			continue;
		};
		let (station, stock) = by_id.entry(market_id).or_insert_with(|| {
			(
				Station {
					market_id,
					facts: json!({
						"station_name": row["name"],
						"station_type": row["type"],
						"star_system": row["system"]["name"],
						"system_address": row["system"]["address"],
						"distance_ly": row["distance_ly"],
						"arrival_ls": row["arrival_ls"],
						"largest_pad": row["largest_pad"],
					}),
					observed_at: row["market_at"].as_str().map(str::to_owned),
					distance_ly: row["distance_ly"].as_f64().unwrap_or(f64::INFINITY),
					prices: BTreeMap::new(),
				},
				BTreeMap::new(),
			)
		});
		// Separate searches can straddle a market update. Do not attribute
		// offers from different snapshots to one observation time.
		if station.observed_at.as_deref() != row["market_at"].as_str()
			|| stock.contains_key(&requirement)
		{
			stock.insert(requirement.clone(), 0);
			station.prices.remove(&requirement);
		} else {
			stock.insert(requirement.clone(), units);
			station.prices.insert(requirement, price);
		}
	}
	let mut markets: Vec<_> = by_id.into_values().collect();
	markets.sort_by(|(a, _), (b, _)| {
		a.distance_ly
			.total_cmp(&b.distance_ly)
			.then(a.market_id.cmp(&b.market_id))
	});
	let truncated = markets
		.iter()
		.skip(MAX_STATIONS)
		.flat_map(|(_, stock)| stock.keys().cloned())
		.collect();
	markets.truncate(MAX_STATIONS);
	let markets = markets
		.into_iter()
		.map(|(station, stock)| Market {
			source: Source::Public(station),
			stock: Some(stock),
			dock: None,
		})
		.collect();
	(markets, truncated)
}

fn left(deadline: Instant) -> Duration {
	deadline.saturating_duration_since(Instant::now())
}

/// Reads public supply near the depot within one time budget. Private
/// markets with stock are checked against the pad and arrival filters; one
/// that cannot be checked is excluded as `dock_unverified`.
pub(crate) async fn gather(
	galaxy: Option<GalaxyReader>,
	depot: &Depot,
	private: &mut [Market],
	options: Options,
	limits: Limits,
) -> (Context, Vec<Market>) {
	let checks: Vec<usize> = private
		.iter()
		.enumerate()
		.filter(|(_, market)| {
			options.filters_docking()
				&& market.has_stock()
				&& Some(market.source.market_id()) != depot.market_id
		})
		.map(|(at, _)| at)
		.collect();
	for at in &checks {
		private[*at].dock = Some("dock_unverified");
	}
	let context = Context::new(options);
	let Some(galaxy) = galaxy else {
		return (context.unavailable("galaxy_not_configured"), Vec::new());
	};
	let deadline = Instant::now() + BUDGET;
	let Ok(Ok(mut db)) = timeout(left(deadline), galaxy.acquire()).await else {
		return (context.unavailable("galaxy_query_busy"), Vec::new());
	};
	if !matches!(
		timeout(left(deadline), search::is_ready(&mut db)).await,
		Ok(Ok(true))
	) {
		db.close_on_drop();
		return (context.unavailable("typed_galaxy_unavailable"), Vec::new());
	}
	for at in checks {
		let id = private[at].source.market_id();
		let Ok(station) = read_station(&mut db, id, deadline).await else {
			db.close_on_drop();
			return (context.unavailable("galaxy_query_failed"), Vec::new());
		};
		private[at].dock = dock_check(station.as_ref(), options);
	}
	search_near(db, depot, context, options, limits, deadline).await
}

async fn read_station(
	db: &mut Connection,
	id: u64,
	deadline: Instant,
) -> Result<Option<Value>, ()> {
	let request = StationRead {
		id: id.to_string(),
		market: false,
		outfitting: false,
	};
	match timeout(left(deadline), search::read_station(db, &request)).await {
		Ok(Ok(station)) => Ok(station),
		// An ID beyond the signed range is in no table.
		Ok(Err(error)) if error.downcast_ref::<Refused>().is_some() => Ok(None),
		_ => Err(()),
	}
}

/// The depot's position: its own station report, or else the system that the
/// commander's docking evidence names. Never the commander's location.
async fn depot_position(
	db: &mut Connection,
	depot: &Depot,
	deadline: Instant,
) -> Result<Option<([f64; 3], Value)>, ()> {
	if let Some(id) = depot.market_id
		&& let Some(station) = read_station(db, id, deadline).await?
		&& let Ok(center) =
			serde_json::from_value::<[f64; 3]>(station["system"]["position_ly"].clone())
	{
		return Ok(Some((
			center,
			json!({"source":"public_station","market_id":id.to_string(),"position_ly":center}),
		)));
	}
	let Some(address) = depot.view["site"]["identity"]["system_address"].as_str() else {
		return Ok(None);
	};
	match timeout(left(deadline), search::locate(db, address)).await {
		Ok(Ok(Some(place))) if place.address.to_string() == address => Ok(Some((
			place.position_ly,
			json!({"source":"depot_system","system_address":address,"position_ly":place.position_ly}),
		))),
		Ok(Ok(_)) => Ok(None),
		_ => Err(()),
	}
}

// The nearest search is complete when it fills its limit, even if the
// radius extends farther. Those rows may later fail the exact age check.
fn coverage(complete: bool, rows: usize, limit: usize) -> &'static str {
	if !complete {
		"public_search_incomplete"
	} else if rows >= limit {
		"public_row_limit"
	} else {
		"complete"
	}
}

async fn search_near(
	mut db: Connection,
	depot: &Depot,
	mut context: Context,
	options: Options,
	limits: Limits,
	deadline: Instant,
) -> (Context, Vec<Market>) {
	let center = match depot_position(&mut db, depot, deadline).await {
		Ok(Some((center, described))) => {
			context.center = described;
			center
		}
		Ok(None) => {
			context.status = "depot_position_unknown";
			return (context, Vec::new());
		}
		Err(()) => {
			db.close_on_drop();
			return (context.unavailable("galaxy_query_failed"), Vec::new());
		}
	};
	let Ok(near) = Near::new(center, options.radius_ly, options.rows) else {
		return (context.unavailable("galaxy_query_failed"), Vec::new());
	};
	let mut rows = Vec::new();
	for requirement in depot.requirements.iter().take(MAX_COMMODITIES) {
		let budget = left(deadline);
		if budget.is_zero() {
			break;
		}
		let request = market_search(&requirement.name, options, limits);
		let found = timeout(
			budget,
			search::find_markets(&mut db, &request, &near, budget.min(SEARCH_TIME)),
		)
		.await;
		let state = match found {
			Ok(Ok(found)) => {
				let state = coverage(found.search_complete, found.rows.len(), near.limit());
				rows.extend(
					found
						.rows
						.into_iter()
						.map(|row| (requirement.name.clone(), row)),
				);
				state
			}
			Ok(Err(error)) if error.downcast_ref::<Refused>().is_some() => {
				"unknown_public_commodity"
			}
			Ok(Err(error)) => {
				crate::failure::log_cause("public_search_failed", error);
				"public_search_failed"
			}
			Err(_) => "public_search_timeout",
		};
		context.coverage.insert(requirement.name.clone(), state);
		if matches!(state, "public_search_failed" | "public_search_timeout") {
			db.close_on_drop();
			break;
		}
	}
	for requirement in &depot.requirements {
		context
			.coverage
			.entry(requirement.name.clone())
			.or_insert("public_search_not_run");
	}
	let (markets, truncated) = stations(rows);
	context.stations_truncated = !truncated.is_empty();
	for name in truncated {
		context.coverage.insert(name, "public_stations_truncated");
	}
	(context, markets)
}

/// For each remaining requirement: `supplied` if any eligible market has it,
/// `no_known_supply` if none does and every source was read in full, else
/// `incomplete_evidence` with the reasons.
pub(crate) fn requirement_status(
	requirements: &[Requirement],
	assessed: &[(&Market, Outcome<'_>)],
	private_truncated: bool,
	context: &Context,
) -> Vec<Value> {
	requirements
		.iter()
		.map(|requirement| {
			let mut private = 0;
			let mut public = 0;
			let mut reasons = BTreeSet::new();
			for (market, outcome) in assessed {
				match outcome {
					Ok(stock) if stock.get(&requirement.name).is_some_and(|units| *units > 0) => {
						if market.source.is_private() {
							private += 1;
						} else {
							public += 1;
						}
					}
					// A later offer can be fresh even if the station's first row
					// was stale. Preserve the ambiguity regardless of that age check.
					_ if !market.source.is_private()
						&& market
							.stock
							.as_ref()
							.and_then(|stock| stock.get(&requirement.name))
							== Some(&0) =>
					{
						reasons.insert("ambiguous_public_offer");
					}
					Err("partial") if market.source.is_private() => {
						reasons.insert("private_snapshot_partial");
					}
					// Public searches may omit goods in the older snapshot.
					Err(
						reason @ ("dock_unverified"
						| "pad_unknown"
						| "arrival_unknown"
						| "superseded_by_public_market"),
					) if market.stock.as_ref().is_some_and(|stock| {
						stock.get(&requirement.name).is_some_and(|units| *units > 0)
					}) =>
					{
						reasons.insert(*reason);
					}
					_ => {}
				}
			}
			if private_truncated {
				reasons.insert("private_candidates_truncated");
			}
			if let Some(gap) = context.gap(&requirement.name) {
				reasons.insert(gap);
			}
			let status = if private + public > 0 {
				"supplied"
			} else if reasons.is_empty() {
				"no_known_supply"
			} else {
				"incomplete_evidence"
			};
			json!({
				"commodity": requirement.name,
				"display_name": requirement.display_name,
				"remaining": requirement.remaining,
				"status": status,
				"private_candidates": private,
				"public_candidates": public,
				"incomplete_reasons": reasons,
			})
		})
		.collect()
}

/// Which requirements to list, and how many candidates of each source.
#[derive(Clone, Copy)]
pub(crate) struct Selection<'a> {
	pub(crate) commodity: Option<&'a str>,
	pub(crate) limit: usize,
}

impl Depot {
	/// Select before loading inventories and applying the public search budget.
	pub(crate) fn select_commodity(&mut self, name: &str) {
		self.requirements
			.retain(|requirement| matches(requirement, name));
	}

	pub(crate) fn requirements_empty(&self) -> bool {
		self.requirements.is_empty()
	}
}

fn matches(requirement: &Requirement, commodity: &str) -> bool {
	let needle = edd_commander::construction::commodity_key(commodity);
	(!needle.is_empty() && needle == requirement.name)
		|| commodity.eq_ignore_ascii_case(&requirement.display_name)
}

/// Every eligible source of each remaining requirement, private snapshots
/// newest first and then public stations nearest first. Each candidate keeps
/// its own source and observation time; units are never added across them.
pub(crate) fn sources(
	depot: &Depot,
	markets: &[Market],
	now: DateTime<Utc>,
	limits: Limits,
	private_truncated: bool,
	context: &Context,
	selection: Selection<'_>,
) -> Value {
	let Selection { commodity, limit } = selection;
	let assessed: Vec<(&Market, Assessed)> = markets
		.iter()
		.take_while(|_| depot.needs_markets())
		.map(|market| (market, depot.assess(market, markets, now, limits)))
		.collect();
	let outcomes: Vec<_> = assessed
		.iter()
		.map(|(market, (_, _, outcome))| (*market, *outcome))
		.collect();
	let selected: Vec<&Requirement> = depot
		.requirements
		.iter()
		.filter(|requirement| commodity.is_none_or(|name| matches(requirement, name)))
		.collect();
	let rows: Vec<Value> = selected
		.iter()
		.map(|requirement| {
			let status = requirement_status(
				std::slice::from_ref(requirement),
				&outcomes,
				private_truncated,
				context,
			)
			.remove(0);
			let mut lists = [Vec::new(), Vec::new()];
			for (market, (_, age_seconds, outcome)) in &assessed {
				let Ok(stock) = outcome else { continue };
				let Some(units) = stock.get(&requirement.name).copied().filter(|u| *u > 0) else {
					continue;
				};
				let list = &mut lists[usize::from(!market.source.is_private())];
				if list.len() < limit {
					let mut candidate = market.source.render(*age_seconds, true);
					candidate["stock"] = json!(units);
					candidate["up_to_units"] = json!(units.min(requirement.remaining));
					list.push(candidate);
				}
			}
			let [private, public] = lists;
			let mut out = status;
			out["private"] = json!(private);
			out["public"] = json!(public);
			out
		})
		.collect();
	let gated = !depot.needs_markets();
	let mut out = json!({
		"status": if gated { depot.status } else { "ok" },
		"site": depot.view["site"],
		"transport_gap": depot.view["transport_gap"] == true,
		"max_market_age_seconds": limits.max_market_age_seconds,
		"limit": limit,
		"requirements": if gated { json!([]) } else { json!(rows) },
		"commodity_match": commodity.map(|_| !selected.is_empty()),
		"private_candidates_truncated": private_truncated,
		"public_supply": context.render(),
		"note": "Advice only. Public reports come from other players and may be older than they look; stock may have changed.",
	});
	if depot.status == "ambiguous_station" {
		out["market_ids"] = depot.view["market_ids"].clone();
	}
	out
}

#[cfg(test)]
mod tests;
