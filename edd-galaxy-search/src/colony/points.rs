//! What makes a system a good colony, in points.
//!
//! [`RULES`] is all there is to it. Points are only ever added for what somebody
//! reported, so an unscanned system has few of them, and a scan can only add more.
use super::{Aspect, Weights};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Something that a system has or is near to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Fact {
	LandableRocky,
	/// Rocky, landable and at most 2,000 light-seconds from the arrival star.
	NearLandableRocky,
	LandableRockyIce,
	/// Landable with a high metal content, or rich in metals.
	LandableMetal,
	/// Rings and belts that are metallic, rich in metals or rocky.
	OreRings,
	Landable,
	/// Landable and at most 5,000 light-seconds from the arrival star.
	NearLandable,
	/// Planets and moons.
	Planets,
	EarthLike,
	WaterWorlds,
	AmmoniaWorlds,
	Terraformable,
	/// Bodies with biological signals or a reported genus.
	Life,
	/// Bodies whose rings are pristine.
	PristineRings,
	Hotspots,
	BlackHoles,
	NeutronStars,
	/// Light-years to the home or supply system, or else to the center.
	Home,
	/// Light-years to an inhabited system that produces building materials.
	SupplyHub,
	/// Inhabited systems from which a claim can be made.
	Neighbors,
	/// A Fortified system or Stronghold of a power that reaches the system.
	PowerSupport,
}

/// How much a fact is worth.
#[derive(Clone, Copy)]
enum Worth {
	/// So many points for the first, and for each more.
	Count { first: f64, more: f64, most: f64 },
	/// `most` at no distance, and evenly less up to `until_ly`, where it is nothing.
	Near { most: f64, until_ly: f64 },
}

const fn count(first: f64, more: f64, most: f64) -> Worth {
	Worth::Count { first, more, most }
}

const fn near(most: f64, until_ly: f64) -> Worth {
	Worth::Near { most, until_ly }
}

/// The points. Those of an aspect add up to its score, which ends at 100.
/// `docs/GALAXY-SEARCH.md` has the same table for readers.
const RULES: [(Aspect, Fact, Worth); 21] = [
	(
		Aspect::Supplies,
		Fact::LandableRocky,
		count(45.0, 5.0, 65.0),
	),
	(
		Aspect::Supplies,
		Fact::NearLandableRocky,
		count(10.0, 0.0, 10.0),
	),
	(
		Aspect::Supplies,
		Fact::LandableRockyIce,
		count(10.0, 0.0, 10.0),
	),
	(
		Aspect::Supplies,
		Fact::LandableMetal,
		count(14.0, 2.0, 20.0),
	),
	(Aspect::Supplies, Fact::OreRings, count(5.0, 0.0, 5.0)),
	(Aspect::Room, Fact::Landable, count(5.0, 5.0, 60.0)),
	(Aspect::Room, Fact::NearLandable, count(4.0, 2.0, 20.0)),
	(Aspect::Room, Fact::Planets, count(1.0, 1.0, 20.0)),
	(Aspect::Special, Fact::EarthLike, count(40.0, 10.0, 60.0)),
	(Aspect::Special, Fact::WaterWorlds, count(20.0, 5.0, 30.0)),
	(Aspect::Special, Fact::AmmoniaWorlds, count(10.0, 0.0, 10.0)),
	(Aspect::Special, Fact::Terraformable, count(5.0, 2.0, 15.0)),
	(Aspect::Special, Fact::Life, count(4.0, 2.0, 10.0)),
	(Aspect::Special, Fact::PristineRings, count(5.0, 5.0, 15.0)),
	(Aspect::Special, Fact::Hotspots, count(2.0, 2.0, 10.0)),
	(Aspect::Special, Fact::BlackHoles, count(25.0, 5.0, 30.0)),
	(Aspect::Special, Fact::NeutronStars, count(15.0, 5.0, 20.0)),
	(Aspect::Location, Fact::Home, near(40.0, 100.0)),
	(Aspect::Location, Fact::SupplyHub, near(30.0, 30.0)),
	(Aspect::Location, Fact::Neighbors, count(2.0, 2.0, 10.0)),
	(Aspect::Location, Fact::PowerSupport, count(20.0, 0.0, 20.0)),
];

impl Worth {
	/// The points for so many of a thing, or for its distance.
	fn of(self, amount: f64) -> f64 {
		match self {
			Self::Count { .. } if amount < 1.0 => 0.0,
			Self::Count { first, more, most } => (first + more * (amount - 1.0)).min(most),
			Self::Near { most, until_ly } => (most * (1.0 - amount / until_ly)).max(0.0),
		}
	}
}

/// How many of each thing are known, or how far away it is. A fact that is missing
/// is unknown or not there.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Facts(BTreeMap<Fact, f64>);

impl Facts {
	pub(super) fn set(&mut self, fact: Fact, amount: f64) {
		self.0.insert(fact, amount);
	}

	pub(super) fn has(&self, fact: Fact) -> bool {
		self.at_least(fact, 1.0)
	}

	pub(super) fn at_least(&self, fact: Fact, least: f64) -> bool {
		self.0.get(&fact).is_some_and(|amount| *amount >= least)
	}

	/// Each reason for the score of an aspect: the thing, how much of it, and its points.
	fn reasons(&self, aspect: Aspect) -> impl Iterator<Item = (Fact, Worth, f64, f64)> {
		RULES.into_iter().filter_map(move |(of, fact, worth)| {
			let amount = *self.0.get(&fact).filter(|_| of == aspect)?;
			let points = worth.of(amount);
			(points > 0.0).then_some((fact, worth, amount, points))
		})
	}

	fn score(&self, aspect: Aspect) -> f64 {
		// The sum of nothing would be -0.0.
		self.reasons(aspect)
			.fold(0.0, |sum, (.., points)| sum + points)
			.min(100.0)
	}

	/// The mean of the scores by these weights, of which one is above 0.
	pub(super) fn total(&self, weights: Weights) -> f64 {
		let each = weights.each();
		let points = each.map(|(aspect, weight)| self.score(aspect) * weight);
		points.iter().sum::<f64>() / each.iter().map(|(_, weight)| weight).sum::<f64>()
	}

	/// The scores with their reasons, for an answer.
	pub(super) fn scores(&self) -> BTreeMap<&'static str, Value> {
		let of = |aspect| {
			let reasons = self.reasons(aspect).map(|(fact, worth, amount, points)| {
				let points = round(points, 10.0);
				match worth {
					Worth::Count { .. } => json!({"fact": fact, "count": amount, "points": points}),
					Worth::Near { .. } => {
						json!({"fact": fact, "distance_ly": round(amount, 100.0), "points": points})
					}
				}
			});
			json!({"score": round(self.score(aspect), 10.0), "reasons": reasons.collect::<Vec<_>>()})
		};
		BTreeMap::from([
			("supplies", of(Aspect::Supplies)),
			("room", of(Aspect::Room)),
			("special", of(Aspect::Special)),
			("location", of(Aspect::Location)),
		])
	}
}

pub(super) fn round(value: f64, parts: f64) -> f64 {
	(value * parts).round() / parts
}

#[cfg(test)]
mod tests {
	use super::*;

	fn facts(some: &[(Fact, f64)]) -> Facts {
		Facts(some.iter().copied().collect())
	}

	fn scores(facts: &Facts) -> [f64; 4] {
		let scores = facts.scores();
		["supplies", "room", "special", "location"]
			.map(|aspect| scores[aspect]["score"].as_f64().expect("a score"))
	}

	#[test]
	fn a_system_that_builds_its_own_supplies() {
		let system = facts(&[
			(Fact::LandableRocky, 3.0),
			(Fact::NearLandableRocky, 1.0),
			(Fact::LandableMetal, 2.0),
			(Fact::Landable, 5.0),
			(Fact::NearLandable, 5.0),
			(Fact::Planets, 7.0),
		]);
		assert_eq!(scores(&system), [81.0, 44.0, 0.0, 0.0]);
		assert_eq!(
			system.scores()["supplies"]["reasons"][0],
			json!({"fact": "landable_rocky", "count": 3.0, "points": 55.0})
		);
	}

	#[test]
	fn a_showpiece_ends_at_100() {
		let system = facts(&[
			(Fact::EarthLike, 2.0),
			(Fact::WaterWorlds, 1.0),
			(Fact::BlackHoles, 1.0),
			(Fact::Life, 9.0),
		]);
		assert_eq!(scores(&system), [0.0, 0.0, 100.0, 0.0]);
	}

	#[test]
	fn a_place_is_worth_less_the_farther_it_is() {
		let at = |home, hub| scores(&facts(&[(Fact::Home, home), (Fact::SupplyHub, hub)]))[3];
		assert_eq!(at(0.0, 0.0), 70.0);
		assert_eq!(at(50.0, 15.0), 35.0);
		assert_eq!(at(100.0, 30.0), 0.0);
		assert_eq!(at(900.0, 80.0), 0.0, "never less than nothing");
	}

	#[test]
	fn weights_decide_the_total_and_not_the_scores() {
		let system = facts(&[(Fact::EarthLike, 1.0), (Fact::Home, 25.0)]);
		let weights = |special, location| Weights {
			supplies: 0,
			room: 0,
			special,
			location,
		};
		assert_eq!(system.total(weights(10, 0)), 40.0);
		assert_eq!(system.total(weights(0, 3)), 30.0);
		assert_eq!(system.total(weights(4, 4)), 35.0);
		assert_eq!(scores(&system), [0.0, 0.0, 40.0, 30.0]);
	}

	/// Whoever scans more finds more, so a low score of an unscanned system says little.
	#[test]
	fn another_fact_never_costs_points() {
		assert_eq!(scores(&Facts::default()), [0.0; 4]);
		for (_, fact, worth) in RULES {
			let ascending = match worth {
				Worth::Count { .. } => [0.0, 1.0, 2.0, 50.0],
				Worth::Near { until_ly, .. } => [until_ly, 20.0, 10.0, 0.0],
			};
			let points = ascending.map(|amount| worth.of(amount));
			assert!(points.is_sorted(), "{fact:?} {points:?}");
			assert!(points[0] <= 0.0 && points[1] > 0.0, "{fact:?} {points:?}");
		}
	}
}
