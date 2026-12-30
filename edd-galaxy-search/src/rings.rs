//! Rings with hotspots of a mineral, each with the best place to sell it nearby.
use crate::{
	MarketFound, Place,
	body::{RING_KEY, Signal},
};
use anyhow::Result;
use chrono::{DateTime, Utc};
use edd_galaxy_model::{
	report::FIRST_BELT,
	vocabulary::{BODY_SIGNAL, RING_CLASS, Vocabulary},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{cmp::Reverse, collections::BTreeSet};

/// How the rings are ordered, in words.
pub(crate) const RANKING: &str = "most hotspots of the mineral on the ring, then most hotspots of other minerals on the same ring, then nearest";

/// What a ring must have, with the names of the request.
pub(crate) struct Wanted<'a> {
	pub mineral: &'a str,
	pub min_count: Option<i16>,
	pub ring_classes: &'a [String],
}

impl Wanted<'_> {
	fn is_mineral(&self, name: &str) -> bool {
		same(&BODY_SIGNAL, name, self.mineral)
	}

	fn has_class(&self, class: Option<&str>) -> bool {
		self.ring_classes.is_empty()
			|| class.is_some_and(|class| {
				self.ring_classes
					.iter()
					.any(|wanted| same(&RING_CLASS, class, wanted))
			})
	}
}

/// Whether two spellings name the same value: by the model's code, or for a
/// value only the store knows, by case-insensitive name as in `terms::codes`.
fn same(vocabulary: &Vocabulary, one: &str, other: &str) -> bool {
	match (vocabulary.code(one), vocabulary.code(other)) {
		(Some(one), Some(other)) => one == other,
		_ => one.to_lowercase() == other.trim().to_lowercase(),
	}
}

/// The name of a ring. The store leaves it out if the name of the body and the
/// ordinal give it, so without this an ordinary ring would look unnamed.
pub(crate) fn ring_name(ring: &Value, body: &Value, ordinal: i64) -> Option<String> {
	if let Some(name) = ring["name"].as_str() {
		return Some(name.to_owned());
	}
	let first_belt = i64::from(FIRST_BELT);
	let (kind, place) = if ordinal >= first_belt {
		("Belt", ordinal - first_belt)
	} else {
		("Ring", ordinal - 1)
	};
	let letter = char::from(b'A' + u8::try_from(place).ok().filter(|place| *place < 26)?);
	Some(format!("{} {letter} {kind}", body["name"].as_str()?))
}

/// One ring with hotspots of the mineral, and its place in the order.
pub(crate) struct Ring {
	pub row: Value,
	/// The system to sell from.
	pub system: Place,
	count: i64,
	others: i64,
	distance: f64,
	/// The place of the body in the order of the body search, which breaks ties
	/// by the exact distance and then by identity.
	body: usize,
	ordinal: i64,
}

impl Ring {
	/// The ring with that ordinal, if it matches. `place` is that of the body.
	fn of(
		body: &Value,
		place: usize,
		ordinal: i64,
		signals: &[Signal],
		wanted: &Wanted<'_>,
	) -> Result<Option<Self>> {
		let ring = body["rings"]
			.as_array()
			.and_then(|rings| rings.iter().find(|ring| ring["ordinal"] == ordinal))
			.unwrap_or(&Value::Null);
		if !wanted.has_class(ring["class"].as_str()) {
			return Ok(None);
		}
		let (hotspots, others): (Vec<_>, Vec<_>) = signals
			.iter()
			.filter(|signal| signal.ring == Some(ordinal))
			.partition(|signal| wanted.is_mineral(signal.name()));
		let Some(hotspot) = hotspots.last() else {
			return Ok(None);
		};
		let count = hotspot.count;
		if wanted
			.min_count
			.is_some_and(|least| count.is_none_or(|count| count < i64::from(least)))
		{
			return Ok(None);
		}
		let other_count = others.iter().filter_map(|signal| signal.count).sum();
		let others: Vec<_> = others
			.iter()
			.map(|signal| json!({"name": signal.name(), "count": signal.count}))
			.collect();
		let system = &body["system"];
		Ok(Some(Self {
			row: json!({
				"system": system,
				"distance_ly": body["distance_ly"],
				"body_id": body["body_id"],
				"body_name": body["name"],
				"arrival_ls": body["arrival_ls"],
				"reserve": body["reserve"],
				"ring": {
					"ordinal": ordinal,
					"name": ring_name(ring, body, ordinal),
					"class": ring["class"],
					"signals_at": ring["signals_at"],
				},
				"hotspot_count": count,
				"other_hotspots": others,
				"other_hotspot_count": other_count,
				"body_signals_at": body["signals_at"],
				"scanned_at": body["scanned_at"],
			}),
			system: Place::of_row(system)?,
			count: count.unwrap_or(0),
			others: other_count,
			distance: body["exact_distance_ly"].as_f64().unwrap_or(f64::INFINITY),
			body: place,
			ordinal,
		}))
	}

	fn order(&self) -> (Reverse<i64>, Reverse<i64>, f64, usize, i64) {
		(
			Reverse(self.count),
			Reverse(self.others.min(RING_KEY - 1)),
			self.distance,
			self.body,
			self.ordinal,
		)
	}
}

/// Takes the rings that match out of body rows, in the order of [`RANKING`], at
/// most `limit` of them. The rows come from [`crate::body::find_by_best_ring`]
/// in its order, so the best `limit` rings are among them.
///
/// # Errors
/// Returns an error if a matching body has no valid system.
pub(crate) fn rings(bodies: &[Value], wanted: &Wanted<'_>, limit: usize) -> Result<Vec<Ring>> {
	let mut rings = Vec::new();
	for (place, body) in bodies.iter().enumerate() {
		let signals = Signal::of(body);
		let with_mineral: BTreeSet<i64> = signals
			.iter()
			.filter(|signal| wanted.is_mineral(signal.name()))
			.filter_map(|signal| signal.ring)
			.collect();
		for ordinal in with_mineral {
			rings.extend(Ring::of(body, place, ordinal, &signals, wanted)?);
		}
	}
	rings.sort_by(|a, b| {
		let (a, b) = (a.order(), b.order());
		(a.0, a.1)
			.cmp(&(b.0, b.1))
			.then(a.2.total_cmp(&b.2))
			.then((a.3, a.4).cmp(&(b.3, b.4)))
	});
	rings.truncate(limit);
	Ok(rings)
}

/// What the search for a buyer around one system found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SellStatus {
	/// The whole sell radius was searched, and this is the best price in it.
	Found,
	/// The whole sell radius was searched, and no market buys enough of it.
	NoSellInRange,
	/// Time ran out within the sell radius. A buyer, if any, is the best one
	/// within `searched_radius_ly`, and a better one may be farther.
	Partial,
	/// Time ran out before any of the sell radius could be covered.
	Timeout,
}

/// The best sell for a ring, from a sell-side market search around its system,
/// or why there is none. `markets` is `None` if there was no time to search.
pub(crate) fn best_sell(markets: Option<&MarketFound>, now: DateTime<Utc>) -> (SellStatus, Value) {
	let Some(markets) = markets else {
		return (
			SellStatus::Timeout,
			json!({"status": SellStatus::Timeout, "best": null,
				"search_complete": false, "searched_radius_ly": 0.0}),
		);
	};
	let best = markets.rows.first().map(|row| {
		let station = &row.station;
		let age_hours = station.market_at.as_ref().map(|at| {
			#[expect(
				clippy::cast_precision_loss,
				reason = "minutes of a market's age are far below 2^52"
			)]
			let hours = (now - at.instant().with_timezone(&Utc)).num_minutes() as f64 / 60.0;
			(hours * 10.0).round() / 10.0
		});
		json!({
			"station": {"id": station.id, "name": station.name, "type": station.station_type,
				"system": station.system, "arrival_ls": station.arrival_ls,
				"largest_pad": station.largest_pad},
			"sell_price": row.sell_price,
			"demand": row.demand,
			"distance_ly": row.distance_ly,
			"market_at": station.market_at,
			"age_hours": age_hours,
			"technology_broker": row.technology_broker,
		})
	});
	let status = match (markets.search_complete, best.is_some()) {
		(false, false) if markets.searched_radius_ly == 0.0 => SellStatus::Timeout,
		(false, _) => SellStatus::Partial,
		(true, true) => SellStatus::Found,
		(true, false) => SellStatus::NoSellInRange,
	};
	(
		status,
		json!({"status": status, "best": best,
			"search_complete": markets.search_complete,
			"searched_radius_ly": markets.searched_radius_ly}),
	)
}

/// How complete the searches for a buyer were around the systems of the rings.
///
/// Each system counts in one of the four numbers. They are named like `sell.status` of a
/// ring.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SellCoverage {
	/// Systems with at least one of the rings.
	pub systems: usize,
	/// Systems for which the whole sell radius was searched, and a buyer found.
	pub found: usize,
	/// Systems for which the whole sell radius was searched without finding a buyer.
	pub no_sell_in_range: usize,
	/// Systems for which the time was up halfway. A better buyer, or any, can be missing.
	pub partial: usize,
	/// Systems for which no time was left to look for a buyer.
	pub timeout: usize,
	/// Whether the sell radius was searched completely around every system.
	pub complete: bool,
}

impl SellCoverage {
	pub(crate) fn new() -> Self {
		Self {
			complete: true,
			..Self::default()
		}
	}

	pub(crate) fn count(&mut self, status: SellStatus) {
		self.systems += 1;
		match status {
			SellStatus::Found => self.found += 1,
			SellStatus::NoSellInRange => self.no_sell_in_range += 1,
			SellStatus::Partial => self.partial += 1,
			SellStatus::Timeout => self.timeout += 1,
		}
		self.complete = self.partial == 0 && self.timeout == 0;
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Found, market::row::tests::offer};

	fn body(address: &str, distance: f64, body_id: i64, rings: &Value, signals: &Value) -> Value {
		json!({
			"system": {"address": address, "name": format!("S{address}"), "position_ly": [distance, 0.0, 0.0]},
			"distance_ly": distance, "exact_distance_ly": distance, "body_id": body_id, "name": format!("S{address} {body_id}"),
			"arrival_ls": null, "reserve": null, "rings": rings, "signals": signals,
			"signals_at": "2026-01-02T00:00:00Z", "scanned_at": null,
		})
	}

	fn wanted(classes: &[String], min_count: Option<i16>) -> Wanted<'_> {
		Wanted {
			mineral: "platinum",
			min_count,
			ring_classes: classes,
		}
	}

	fn label(ring: &Ring) -> String {
		format!(
			"{}:{}",
			ring.row["body_name"].as_str().unwrap(),
			ring.row["ring"]["ordinal"]
		)
	}

	/// Two bodies, one with two matching rings and an unmatched one.
	fn bodies() -> Vec<Value> {
		vec![
			body(
				"10",
				5.0,
				1,
				&json!([
					{"ordinal": 1, "name": "A Ring", "class": "Metallic", "signals_at": "2026-01-02T00:00:00Z"},
					{"ordinal": 2, "name": "B Ring", "class": "Icy", "signals_at": null},
					{"ordinal": 3, "name": "C Ring", "class": "Rocky", "signals_at": null},
				]),
				&json!([
					{"name": "Platinum", "count": 1, "ring": 1},
					{"name": "Painite", "count": 2, "ring": 1},
					{"name": "Platinum", "count": 1, "ring": 2},
					{"name": "Alexandrite", "count": 3, "ring": 3},
					{"name": "Biological", "count": 2, "ring": null},
				]),
			),
			body(
				"20",
				30.0,
				2,
				&json!([{"ordinal": 1, "name": null, "class": null, "signals_at": null}]),
				&json!([{"name": "Platinum", "count": 3, "ring": 1}]),
			),
		]
	}

	#[test]
	fn store_only_names_keep_their_punctuation() {
		assert!(same(&BODY_SIGNAL, "New-Ice", " new-ice "));
		assert!(!same(&BODY_SIGNAL, "New-Ice", "New Ice"));
	}

	#[test]
	fn an_ordinary_ring_gets_its_name_back() {
		let body = json!({"name": "Example 2"});
		let unnamed = json!({"name": null});
		for (ordinal, name) in [
			(1, Some("Example 2 A Ring")),
			(2, Some("Example 2 B Ring")),
			(101, Some("Example 2 A Belt")),
			(0, None),
			(27, None),
		] {
			assert_eq!(ring_name(&unnamed, &body, ordinal).as_deref(), name);
		}
		let halo = json!({"name": "Halo"});
		assert_eq!(ring_name(&halo, &body, 1).as_deref(), Some("Halo"));
		assert_eq!(ring_name(&unnamed, &json!({"name": null}), 1), None);
	}

	#[test]
	fn rings_rank_by_count_then_others_then_distance() {
		let found = rings(&bodies(), &wanted(&[], None), 10).unwrap();
		let labels: Vec<_> = found.iter().map(label).collect();
		assert_eq!(labels, ["S20 2:1", "S10 1:1", "S10 1:2"]);
		let first = &found[1].row;
		assert_eq!(first["hotspot_count"], 1);
		assert_eq!(first["other_hotspot_count"], 2);
		assert_eq!(
			first["other_hotspots"],
			json!([{"name": "Painite", "count": 2}])
		);
		assert_eq!(first["ring"]["class"], "Metallic");
		assert_eq!(first["ring"]["signals_at"], "2026-01-02T00:00:00Z");
		// The ring without the mineral is left out, and so is a surface signal.
		assert!(found.iter().all(|ring| ring.row["ring"]["ordinal"] != 3));
	}

	#[test]
	fn the_limit_counts_rings_after_ranking() {
		let found = rings(&bodies(), &wanted(&[], None), 2).unwrap();
		let labels: Vec<_> = found.iter().map(label).collect();
		assert_eq!(labels, ["S20 2:1", "S10 1:1"]);
	}

	#[test]
	fn unknown_class_and_reserve_stay_unknown() {
		let found = rings(&bodies(), &wanted(&[], None), 10).unwrap();
		let unknown = &found[0].row;
		assert!(unknown["ring"]["class"].is_null());
		assert!(unknown["reserve"].is_null());
		assert!(unknown["arrival_ls"].is_null());
		// An unknown class matches no class filter.
		let classes = vec!["metallic".to_owned()];
		let found = rings(&bodies(), &wanted(&classes, None), 10).unwrap();
		let labels: Vec<_> = found.iter().map(label).collect();
		assert_eq!(labels, ["S10 1:1"]);
	}

	#[test]
	fn min_count_applies_to_each_ring() {
		let found = rings(&bodies(), &wanted(&[], Some(2)), 10).unwrap();
		let labels: Vec<_> = found.iter().map(label).collect();
		assert_eq!(labels, ["S20 2:1"]);
	}

	#[test]
	fn tied_secondary_rings_use_exact_distance_before_the_limit() {
		// The farther body came first because of a better primary ring.
		let mut far = body(
			"1",
			1.0,
			1,
			&json!([]),
			&json!([
				{"name":"platinum","count":3,"ring":1},
				{"name":"platinum","count":2,"ring":2}
			]),
		);
		let mut near = body(
			"2",
			1.0,
			1,
			&json!([]),
			&json!([
				{"name":"platinum","count":2,"ring":1}
			]),
		);
		far["exact_distance_ly"] = json!(1.004);
		near["exact_distance_ly"] = json!(1.001);
		let found = rings(&[far, near], &wanted(&[], None), 2).unwrap();
		assert_eq!(found[1].system.address.get(), 2);
		assert!(found[1].row.get("exact_distance_ly").is_none());
	}

	#[test]
	fn large_secondary_counts_still_break_ties() {
		let candidate = |id: &str, distance, others: i64| {
			body(
				id,
				distance,
				1,
				&json!([]),
				&json!([
					{"name":"platinum","count":2,"ring":1},
					{"name":"painite","count":others,"ring":1}
				]),
			)
		};
		let rows = [candidate("1", 2.0, 1001), candidate("2", 1.0, 1000)];
		let best = rings(&rows, &wanted(&[], None), 1).unwrap();
		assert_eq!(best[0].system.address.get(), 1);
	}

	fn markets(rows: Vec<Value>, complete: bool) -> MarketFound {
		let found = Found {
			rows,
			search_complete: complete,
			searched_radius_ly: if complete { 20.0 } else { 7.5 },
		};
		found.try_into().unwrap()
	}

	fn now() -> DateTime<Utc> {
		"2026-01-03T12:00:00Z".parse().unwrap()
	}

	#[test]
	fn the_best_sell_carries_price_demand_distance_and_age() {
		let row = offer(false);
		let (status, sell) = best_sell(Some(&markets(vec![row], true)), now());
		assert_eq!(status, SellStatus::Found);
		assert_eq!(sell["status"], "found");
		assert_eq!(sell["best"]["sell_price"], 900);
		assert_eq!(sell["best"]["demand"], 50);
		assert_eq!(sell["best"]["distance_ly"], 4.5);
		assert_eq!(sell["best"]["age_hours"], 36.0);
		assert_eq!(sell["best"]["station"]["name"], "Port");
		assert_eq!(sell["best"]["station"]["type"], "coriolis");
		assert_eq!(sell["best"]["station"]["largest_pad"], "large");
		assert_eq!(sell["best"]["station"]["system"]["address"], "10477373803");
		assert!(sell["best"]["technology_broker"].is_null());
	}

	#[test]
	fn a_zero_radius_only_rules_out_buyers_when_complete() {
		let mut result = markets(vec![], false);
		result.searched_radius_ly = 0.0;
		assert_eq!(best_sell(Some(&result), now()).0, SellStatus::Timeout);
		result.search_complete = true;
		assert_eq!(best_sell(Some(&result), now()).0, SellStatus::NoSellInRange);
	}

	#[test]
	fn no_sell_in_range_differs_from_partial_and_timeout() {
		let (status, sell) = best_sell(Some(&markets(vec![], true)), now());
		assert_eq!(status, SellStatus::NoSellInRange);
		assert_eq!(sell["status"], "no_sell_in_range");
		assert!(sell["best"].is_null());

		let (status, sell) = best_sell(Some(&markets(vec![], false)), now());
		assert_eq!(status, SellStatus::Partial);
		assert_eq!(sell["searched_radius_ly"], 7.5);

		let row = offer(true);
		let (status, sell) = best_sell(Some(&markets(vec![row], false)), now());
		assert_eq!(status, SellStatus::Partial);
		assert!(sell["best"]["age_hours"].is_null());

		let (status, sell) = best_sell(None, now());
		assert_eq!(status, SellStatus::Timeout);
		assert_eq!(sell["status"], "timeout");

		let mut coverage = SellCoverage::new();
		assert!(coverage.complete);
		for status in [
			SellStatus::Found,
			SellStatus::NoSellInRange,
			SellStatus::Partial,
			SellStatus::Timeout,
		] {
			coverage.count(status);
		}
		assert_eq!(coverage.systems, 4);
		assert!(!coverage.complete);
	}
}
