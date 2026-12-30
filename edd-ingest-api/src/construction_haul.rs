//! Advice from a retained depot report and private market observations,
//! optionally with public market reports near the depot.
use anyhow::Result;
use chrono::{DateTime, FixedOffset, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
	cmp::Reverse,
	collections::{BTreeMap, BTreeSet},
};

mod public;
pub(crate) use public::{
	Context as PublicContext, HAUL_ROWS, Options as PublicOptions, Selection, gather, sources,
};

const MAX_MARKETS: usize = 64;

#[derive(Clone, Copy)]
pub(crate) struct Limits {
	pub(crate) cargo_capacity: u64,
	pub(crate) max_market_age_seconds: u64,
}

#[derive(Debug, Deserialize)]
struct Requirement {
	name: String,
	display_name: String,
	remaining: u64,
}

/// What stands between a depot and a haul to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DepotStatus {
	AmbiguousStation,
	NoReport,
	TransportGap,
	NewerInvalidReport,
	AwaitingReport,
	Complete,
	Failed,
	NothingRemaining,
	/// Nothing, so it is up to the markets.
	#[serde(rename = "no_eligible_market")]
	NeedsMarkets,
}

pub(crate) struct Depot {
	view: Value,
	status: DepotStatus,
	market_id: Option<u64>,
	requirements: Vec<Requirement>,
}

impl Depot {
	pub(crate) fn from_view(view: Value) -> Result<Self> {
		let site = &view["site"];
		let report = &view["snapshot"];
		let mut requirements: Vec<Requirement> = if report.is_null() {
			Vec::new()
		} else {
			serde_json::from_value(report["resources"].clone())?
		};
		requirements.retain(|resource| resource.remaining > 0);
		requirements.sort_by(|a, b| {
			b.remaining
				.cmp(&a.remaining)
				.then_with(|| a.name.cmp(&b.name))
		});
		let status = if view["status"] == "ambiguous_station" {
			DepotStatus::AmbiguousStation
		} else if report.is_null() {
			DepotStatus::NoReport
		} else if view["transport_gap"] == true {
			DepotStatus::TransportGap
		} else if !site["newer_invalid_report"].is_null() && site["newer_invalid_report"] != false {
			DepotStatus::NewerInvalidReport
		} else if site["awaiting_report_after_contribution"] == true {
			DepotStatus::AwaitingReport
		} else if report["construction_complete"] == true {
			DepotStatus::Complete
		} else if report["construction_failed"] == true {
			DepotStatus::Failed
		} else if requirements.is_empty() {
			DepotStatus::NothingRemaining
		} else {
			DepotStatus::NeedsMarkets
		};
		let market_id = site["market_id"].as_str().and_then(|id| id.parse().ok());
		Ok(Self {
			view,
			status,
			market_id,
			requirements,
		})
	}

	pub(crate) fn needs_markets(&self) -> bool {
		self.status == DepotStatus::NeedsMarkets
	}
}

#[derive(Debug, Deserialize)]
pub(crate) struct MarketEvidence {
	pub(crate) snapshot_id: String,
	#[serde(deserialize_with = "market_id")]
	market_id: u64,
	station_name: Option<String>,
	star_system: Option<String>,
	observed_at: Option<String>,
}

fn market_id<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
	let text = String::deserialize(deserializer)?;
	text.parse::<u64>()
		.ok()
		.filter(|id| id.to_string() == text)
		.ok_or_else(|| serde::de::Error::custom("market_id must be a canonical decimal string"))
}

impl MarketEvidence {
	fn time(&self) -> Option<DateTime<FixedOffset>> {
		let value = self.observed_at.as_deref()?;
		if value.len() > 64 {
			return None;
		}
		DateTime::parse_from_rfc3339(value).ok()
	}

	fn render(&self, age_seconds: Option<i64>) -> Value {
		json!({
			"snapshot_id": self.snapshot_id,
			"market_id": self.market_id.to_string(),
			"station_name": self.station_name,
			"star_system": self.star_system,
			"observed_at": self.observed_at,
			"age_seconds": age_seconds,
		})
	}
}

pub(crate) fn shortlist(mut observations: Vec<MarketEvidence>) -> (Vec<MarketEvidence>, bool) {
	observations.sort_by_cached_key(|market| {
		(
			Reverse(market.time()),
			market.market_id,
			market.snapshot_id.clone(),
		)
	});
	let mut seen = BTreeSet::new();
	observations.retain(|market| seen.insert(market.market_id));
	let truncated = observations.len() > MAX_MARKETS;
	observations.truncate(MAX_MARKETS);
	(observations, truncated)
}

/// Where an observation of a market comes from. They are never merged.
pub(crate) enum Source {
	/// The commander's own retained `Market.json` snapshot.
	Private(MarketEvidence),
	/// A public market report in the galaxy store.
	Public(public::Station),
}

impl Source {
	fn market_id(&self) -> u64 {
		match self {
			Self::Private(evidence) => evidence.market_id,
			Self::Public(station) => station.market_id,
		}
	}

	fn time(&self) -> Option<DateTime<FixedOffset>> {
		match self {
			Self::Private(evidence) => evidence.time(),
			Self::Public(station) => station.time(),
		}
	}

	fn is_private(&self) -> bool {
		matches!(self, Self::Private(_))
	}

	/// Labels a private snapshot only when public reports are also considered,
	/// so the default answer stays as it was.
	fn render(&self, age_seconds: Option<i64>, labeled: bool) -> Value {
		match self {
			Self::Private(evidence) => {
				let mut out = evidence.render(age_seconds);
				if labeled {
					out["source"] = json!("private_snapshot");
				}
				out
			}
			Self::Public(station) => station.render(age_seconds),
		}
	}
}

pub(crate) struct Market {
	source: Source,
	stock: Option<BTreeMap<String, u64>>,
	/// Why the stated ship cannot use this market, if a pad or arrival filter
	/// excludes it.
	dock: Option<&'static str>,
}

impl Market {
	fn has_stock(&self) -> bool {
		self.stock
			.as_ref()
			.is_some_and(|stock| stock.values().any(|units| *units > 0))
	}
}

/// The stock a market can supply, or why it supplies nothing.
type Outcome<'a> = Result<&'a BTreeMap<String, u64>, &'static str>;
type Assessed<'a> = (Option<DateTime<FixedOffset>>, Option<i64>, Outcome<'a>);

impl Depot {
	#[expect(
		clippy::cast_possible_wrap,
		reason = "the validated maximum market age is at most seven days"
	)]
	fn freshness(
		&self,
		market_id: u64,
		time: Option<DateTime<FixedOffset>>,
		now: DateTime<Utc>,
		limits: Limits,
	) -> (
		Option<DateTime<FixedOffset>>,
		Option<i64>,
		Option<&'static str>,
	) {
		if Some(market_id) == self.market_id {
			return (time, None, Some("depot_market"));
		}
		let Some(age) = time.map(|time| now.signed_duration_since(time)) else {
			return (None, None, Some("unknown_age"));
		};
		if age < chrono::TimeDelta::seconds(-300) {
			return (time, None, Some("unknown_age"));
		}
		let reason = (age > chrono::TimeDelta::seconds(limits.max_market_age_seconds as i64))
			.then_some("stale");
		(time, Some(age.num_seconds()), reason)
	}

	pub(crate) fn needs_body(
		&self,
		evidence: &MarketEvidence,
		now: DateTime<Utc>,
		limits: Limits,
	) -> bool {
		self.needs_markets()
			&& self
				.freshness(evidence.market_id, evidence.time(), now, limits)
				.2
				.is_none()
	}

	pub(crate) fn market(&self, evidence: MarketEvidence, body: Option<&Value>) -> Market {
		Market {
			stock: body.and_then(|body| observed_stock(body, &self.requirements)),
			source: Source::Private(evidence),
			dock: None,
		}
	}

	/// Age, then the ship's filters, then whether the stock could be read.
	fn assess<'a>(
		&self,
		market: &'a Market,
		markets: &[Market],
		now: DateTime<Utc>,
		limits: Limits,
	) -> Assessed<'a> {
		let (time, age_seconds, exclusion) =
			self.freshness(market.source.market_id(), market.source.time(), now, limits);
		// Do not rank an older report ahead of newer evidence merely because
		// it lists more stock. Private snapshots break ties at equal game time.
		if exclusion.is_none()
			&& let Some(other) = markets.iter().find(|other| {
				other.source.is_private() != market.source.is_private()
					&& other.source.market_id() == market.source.market_id()
			})
			&& let Some(observed) = other.source.time()
			&& observed <= now + chrono::TimeDelta::seconds(300)
			&& (Some(observed), other.source.is_private()) > (time, market.source.is_private())
		{
			let reason = if other.source.is_private() {
				"superseded_by_private_snapshot"
			} else {
				"superseded_by_public_market"
			};
			return (time, age_seconds, Err(reason));
		}
		let outcome = match (exclusion.or(market.dock), &market.stock) {
			(Some(reason), _) => Err(reason),
			(None, Some(stock)) => Ok(stock),
			(None, None) => Err("partial"),
		};
		(time, age_seconds, outcome)
	}
}

/// One pickup: the market that supplies the most units, private or public.
pub(crate) fn suggest(
	depot: &Depot,
	markets: &[Market],
	now: DateTime<Utc>,
	limits: Limits,
	candidates_truncated: bool,
	public: Option<&PublicContext>,
) -> Value {
	let mut summaries = Vec::new();
	let mut assessed = Vec::new();
	let mut best = None;
	let mut market = Value::Null;
	let mut load = Vec::new();
	let mut total_units = 0;
	for candidate in markets.iter().take_while(|_| depot.needs_markets()) {
		let (time, age_seconds, outcome) = depot.assess(candidate, markets, now, limits);
		let evidence = candidate.source.render(age_seconds, public.is_some());
		let reason = match outcome {
			Err(reason) => reason,
			Ok(stock) => {
				let (lines, units) = load_from(&depot.requirements, stock, limits.cargo_capacity);
				if units == 0 {
					"no_matching_stock"
				} else {
					let rank = (units, time, Reverse(candidate.source.market_id()));
					if best.is_none_or(|previous| rank > previous) {
						best = Some(rank);
						market = evidence.clone();
						load = lines;
						total_units = units;
					}
					"eligible"
				}
			}
		};
		assessed.push((candidate, outcome));
		let mut summary = evidence;
		summary["reason"] = json!(reason);
		summaries.push(summary);
	}
	let mut status = if best.is_some() {
		json!("ok")
	} else {
		json!(depot.status)
	};
	let mut requirements = Value::Null;
	if let Some(context) = public {
		let rows: Vec<_> = depot
			.requirements
			.iter()
			.take_while(|_| depot.needs_markets())
			.map(|requirement| {
				public::supply(requirement, &assessed, candidates_truncated, context)
			})
			.collect();
		if best.is_none()
			&& !rows.is_empty()
			&& rows
				.iter()
				.all(|row| row.status == public::SupplyStatus::NoKnownSupply)
		{
			status = json!(public::SupplyStatus::NoKnownSupply);
		}
		requirements = json!(rows);
	}
	let mut out = json!({
		"status": status,
		"site": depot.view["site"],
		"transport_gap": depot.view["transport_gap"] == true,
		"market": market,
		"load": load,
		"total_units": total_units,
		"cargo_capacity": limits.cargo_capacity,
		"max_market_age_seconds": limits.max_market_age_seconds,
		"markets_considered": summaries.len(),
		"market_summaries": summaries,
		"candidates_truncated": candidates_truncated,
		"note": "Advice only. This does not mark cargo loaded or delivered.",
	});
	if depot.status == DepotStatus::AmbiguousStation {
		out["market_ids"] = depot.view["market_ids"].clone();
	}
	if let Some(context) = public {
		out["public_supply"] = context.render();
		out["requirements"] = requirements;
		out["note"] = json!(
			"Advice only. This does not mark cargo loaded or delivered. Public reports come from other players and may be older than they look; stock may have changed."
		);
	}
	out
}

// Keep only relevant rows so the caller can drop each bounded snapshot body
// before opening the next. A duplicate canonical name is ambiguous even if
// one of its rows reports zero stock.
fn observed_stock(body: &Value, requirements: &[Requirement]) -> Option<BTreeMap<String, u64>> {
	let names: BTreeSet<_> = requirements.iter().map(|row| row.name.as_str()).collect();
	let mut stock = BTreeMap::new();
	for row in body.get("Items")?.as_array()? {
		let name = edd_commander_state::construction::commodity_key(row.get("Name")?.as_str()?);
		let units = row.get("Stock")?.as_u64()?;
		let price = row.get("BuyPrice")?.as_u64()?;
		if names.contains(name.as_str()) {
			stock
				.entry(name)
				.and_modify(|units| *units = 0)
				.or_insert(if price > 0 { units } else { 0 });
		}
	}
	Some(stock)
}

#[derive(Serialize)]
struct LoadLine<'a> {
	commodity: &'a str,
	display_name: &'a str,
	quantity: u64,
	remaining: u64,
	stock: u64,
	capacity_left_before_line: u64,
}

fn load_from<'a>(
	requirements: &'a [Requirement],
	stock: &BTreeMap<String, u64>,
	capacity: u64,
) -> (Vec<LoadLine<'a>>, u64) {
	let mut capacity_left = capacity;
	let mut load = Vec::new();
	for requirement in requirements {
		let stock = stock.get(&requirement.name).copied().unwrap_or(0);
		let quantity = requirement.remaining.min(stock).min(capacity_left);
		if quantity > 0 {
			load.push(LoadLine {
				commodity: &requirement.name,
				display_name: &requirement.display_name,
				quantity,
				remaining: requirement.remaining,
				stock,
				capacity_left_before_line: capacity_left,
			});
			capacity_left -= quantity;
			if capacity_left == 0 {
				break;
			}
		}
	}
	(load, capacity - capacity_left)
}

#[cfg(test)]
mod tests {
	use super::*;

	const NOW: &str = "2026-10-31T23:00:00Z";
	const RECENT: &str = "2026-10-31T22:59:00Z";

	fn view(rows: &[(&str, u64)]) -> Value {
		json!({
			"status":"ok",
			"site":{"market_id":"1","latest_observation":{
				"sequence":"9","event_id":"report-digest",
				"observed_at":"2026-10-31T22:50:00Z","received_at_unix":90
			}},
			"snapshot":{"resources":rows.iter().map(|(name, remaining)| json!({
				"name":name,"display_name":format!("Display {name}"),"remaining":remaining
			})).collect::<Vec<_>>()}
		})
	}

	struct Fixture {
		depot: Depot,
		limits: Limits,
		markets: Vec<Market>,
	}

	impl Fixture {
		fn observe(&mut self, evidence: MarketEvidence, body: Option<&Value>) {
			self.markets.push(self.depot.market(evidence, body));
		}

		fn suggest(self, truncated: bool) -> Value {
			suggest(
				&self.depot,
				&self.markets,
				NOW.parse().unwrap(),
				self.limits,
				truncated,
				None,
			)
		}
	}

	fn fixture(view: Value, cargo_capacity: u64) -> Fixture {
		Fixture {
			depot: Depot::from_view(view).unwrap(),
			limits: Limits {
				cargo_capacity,
				max_market_age_seconds: 3600,
			},
			markets: Vec::new(),
		}
	}

	fn evidence(id: u64, timestamp: Option<&str>, snapshot_id: &str) -> MarketEvidence {
		MarketEvidence {
			snapshot_id: snapshot_id.into(),
			market_id: id,
			station_name: Some("Supply".into()),
			star_system: Some("Test System".into()),
			observed_at: timestamp.map(str::to_owned),
		}
	}

	fn row(name: &str, stock: u64, price: u64) -> Value {
		json!({"Name":name,"Stock":stock,"BuyPrice":price})
	}

	#[test]
	fn quantity_respects_each_bound_and_preserves_evidence() {
		for remaining in 0..=4 {
			for stock in 0..=4 {
				for capacity in 1..=4 {
					let mut fixture = fixture(view(&[("steel", remaining)]), capacity);
					fixture.observe(
						evidence(2, Some(RECENT), "market-digest"),
						Some(&json!({
							"Items":[row("$StEeL_NAME;", stock, 1)]
						})),
					);
					let out = fixture.suggest(false);
					let quantity = remaining.min(stock).min(capacity);
					assert_eq!(out["total_units"], quantity);
					assert_eq!(
						out["site"]["latest_observation"],
						view(&[])["site"]["latest_observation"]
					);
					if quantity > 0 {
						assert_eq!(
							out["load"],
							json!([{
								"commodity":"steel","display_name":"Display steel",
								"quantity":quantity,"remaining":remaining,"stock":stock,
								"capacity_left_before_line":capacity
							}])
						);
						assert_eq!(
							out["market"],
							json!({
								"market_id":"2","snapshot_id":"market-digest","station_name":"Supply",
								"star_system":"Test System","observed_at":RECENT,"age_seconds":60
							})
						);
					} else {
						assert_eq!(out["load"], json!([]));
					}
				}
			}
		}
	}

	#[test]
	fn capacity_splits_by_remaining_then_canonical_name() {
		let mut fixture = fixture(
			view(&[
				("steel", 5),
				("copper", 6),
				("aluminum", 5),
				("titanium", 2),
			]),
			8,
		);
		fixture.observe(
			evidence(2, Some(RECENT), "split"),
			Some(&json!({
				"Items":[row("STEEL", 5, 1),row("aluminum", 3, 1),row("copper", 4, 1),row("titanium", 8, 1)]
			})),
		);
		let out = fixture.suggest(false);
		let lines = out["load"].as_array().unwrap();
		assert_eq!(
			lines
				.iter()
				.map(|line| line["commodity"].as_str().unwrap())
				.collect::<Vec<_>>(),
			["copper", "aluminum", "steel"]
		);
		assert_eq!(
			lines
				.iter()
				.map(|line| line["quantity"].as_u64().unwrap())
				.collect::<Vec<_>>(),
			[4, 3, 1]
		);
		assert_eq!(out["total_units"], 8);
	}

	#[test]
	fn report_gates_leave_load_empty_and_distinguish_missing_from_zero() {
		let mut missing = view(&[("steel", 1)]);
		missing["snapshot"] = Value::Null;
		missing["site"]["latest_observation"] = Value::Null;
		let mut awaiting = view(&[("steel", 1)]);
		awaiting["site"]["awaiting_report_after_contribution"] = json!(true);
		let mut complete = view(&[("steel", 1)]);
		complete["snapshot"]["construction_complete"] = json!(true);
		let mut failed = view(&[("steel", 1)]);
		failed["snapshot"]["construction_failed"] = json!(true);
		for (view, status) in [
			(missing, "no_report"),
			(view(&[("steel", 0)]), "nothing_remaining"),
			(awaiting, "awaiting_report"),
			(complete, "complete"),
			(failed, "failed"),
		] {
			let mut fixture = fixture(view, 1);
			fixture.observe(
				evidence(2, Some(RECENT), "ready"),
				Some(&json!({"Items":[row("steel",1,1)]})),
			);
			let out = fixture.suggest(false);
			assert_eq!(out["status"], status);
			assert_eq!(out["load"], json!([]));
			assert_eq!(out["markets_considered"], 0);
		}
	}

	#[test]
	fn newer_invalid_report_blocks_load_before_awaiting_report() {
		let mut view = view(&[("steel", 1)]);
		let invalid_report = json!({"sequence":"10","event_id":"invalid-report"});
		view["site"]["newer_invalid_report"] = invalid_report.clone();
		view["site"]["awaiting_report_after_contribution"] = json!(true);
		let out = fixture(view.clone(), 1).suggest(false);
		assert_eq!(out["status"], "newer_invalid_report");
		assert_eq!(out["site"]["newer_invalid_report"], invalid_report);
		assert_eq!(out["load"], json!([]));
		assert_eq!(out["transport_gap"], false);

		view["site"]["newer_invalid_report"] = json!(false);
		assert_eq!(
			fixture(view.clone(), 1).suggest(false)["status"],
			"awaiting_report"
		);
		view["site"]["newer_invalid_report"] = invalid_report;
		view["snapshot"] = Value::Null;
		assert_eq!(fixture(view, 1).suggest(false)["status"], "no_report");
	}

	#[test]
	fn transport_gap_blocks_load_before_newer_invalid_report() {
		let mut view = view(&[("steel", 1)]);
		view["transport_gap"] = json!(true);
		view["site"]["newer_invalid_report"] = json!({"sequence":"10"});
		let mut haul = fixture(view.clone(), 1);
		haul.observe(
			evidence(2, Some(RECENT), "ready"),
			Some(&json!({"Items":[row("steel",1,1)]})),
		);
		let out = haul.suggest(false);
		assert_eq!(out["status"], "transport_gap");
		assert_eq!(out["load"], json!([]));
		assert_eq!(out["transport_gap"], true);

		view["snapshot"] = Value::Null;
		let out = fixture(view, 1).suggest(false);
		assert_eq!(out["status"], "no_report");
		assert_eq!(out["transport_gap"], true);
	}

	#[test]
	fn old_unknown_partial_depot_and_unloadable_markets_have_explicit_reasons() {
		let mut fixture = fixture(view(&[("steel", 100)]), 100);
		let available = json!({"Items":[row("steel",100,1)]});
		let cases = [
			(1, Some(RECENT), Some(available.clone()), "depot_market"),
			(
				2,
				Some("2026-10-31T21:59:59Z"),
				Some(available.clone()),
				"stale",
			),
			(
				3,
				Some("2026-10-31T23:05:01Z"),
				Some(available.clone()),
				"unknown_age",
			),
			(4, None, Some(available.clone()), "unknown_age"),
			(5, Some("garbled"), Some(available), "unknown_age"),
			(6, Some(RECENT), None, "partial"),
			(7, Some(RECENT), Some(json!({})), "partial"),
			(8, Some(RECENT), Some(json!({"Items":{}})), "partial"),
			(9, Some(RECENT), Some(json!({"Items":[null]})), "partial"),
			(
				10,
				Some(RECENT),
				Some(json!({"Items":[row("steel",100,0)]})),
				"no_matching_stock",
			),
			(
				11,
				Some(RECENT),
				Some(json!({"Items":[row("steel",0,1)]})),
				"no_matching_stock",
			),
			(
				12,
				Some(RECENT),
				Some(json!({"Items":[row("steel",100,1),row("$Steel_Name;",0,1)]})),
				"no_matching_stock",
			),
			(
				13,
				Some(RECENT),
				Some(json!({"Items":[row("copper",100,1)]})),
				"no_matching_stock",
			),
		];
		for (id, timestamp, body, _) in &cases {
			fixture.observe(evidence(*id, *timestamp, "excluded"), body.as_ref());
		}
		let out = fixture.suggest(false);
		assert_eq!(out["status"], "no_eligible_market");
		assert_eq!(out["load"], json!([]));
		for (summary, (_, _, _, reason)) in out["market_summaries"]
			.as_array()
			.unwrap()
			.iter()
			.zip(cases)
		{
			assert_eq!(summary["reason"], reason);
		}
	}

	#[test]
	fn ranking_uses_units_then_game_time_then_numeric_market_id() {
		let mut fixture = fixture(view(&[("steel", 100)]), 100);
		for (id, time, stock) in [
			(9, RECENT, 10),
			(10, RECENT, 10),
			(2, "2026-11-01T00:30:00+02:00", 10),
			(3, NOW, 9),
			(4, "2026-10-31T22:00:00Z", 3),
			(5, "2026-10-31T23:05:00Z", 3),
		] {
			fixture.observe(
				evidence(id, Some(time), "ranked"),
				Some(&json!({"Items":[row("steel",stock,1)]})),
			);
		}
		let out = fixture.suggest(false);
		assert_eq!(out["market"]["market_id"], "9");
		assert_eq!(out["total_units"], 10);
		assert!(
			out["market_summaries"]
				.as_array()
				.unwrap()
				.iter()
				.all(|summary| summary["reason"] == "eligible")
		);
	}

	#[test]
	fn shortlist_keeps_latest_per_id_breaks_snapshot_ties_and_caps_distinct_markets() {
		let mut observations = (2..=67)
			.map(|id| evidence(id, Some(RECENT), "b"))
			.collect::<Vec<_>>();
		observations.extend([
			evidence(2, Some("2026-10-31T22:30:00Z"), "0"),
			evidence(2, Some("2026-11-01T00:59:00+02:00"), "a"),
			evidence(67, Some(NOW), "newest"),
		]);
		let (markets, truncated) = shortlist(observations);
		assert!(truncated);
		assert_eq!(markets.len(), 64);
		assert_eq!(markets[0].snapshot_id, "newest");
		assert_eq!(markets[1].snapshot_id, "a");
		let mut fixture = fixture(view(&[("steel", 1)]), 1);
		for market in markets {
			fixture.observe(market, None);
		}
		let out = fixture.suggest(truncated);
		assert_eq!(out["candidates_truncated"], true);
		assert_eq!(out["markets_considered"], 64);
		assert_eq!(out["market_summaries"].as_array().unwrap().len(), 64);
	}
}
