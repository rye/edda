//! The expeditions of one commander, as the server and the archive backup keep them.
//!
//! Only what can't be read again is here: the plan, when each part of the trip began
//! and ended, and what the public catalog had at each check. What the commander did
//! is in the journal. Nothing of it is published. Times are in Unix seconds.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub const EXPEDITIONS_FILE: &str = ".expeditions";
pub const MAX_EXPEDITIONS_BYTES: usize = 8 * 1024 * 1024;
/// The oldest finished one makes room for a new one.
pub const MAX_EXPEDITIONS: usize = 32;
pub const MAX_EXPEDITION_STOPS: usize = 64;
/// A trip can be finished and resumed so often.
pub const MAX_EXPEDITION_PARTS: usize = 16;
/// The stops, and systems on the way that no catalog had.
pub const MAX_EXPEDITION_SYSTEMS: usize = 192;
pub const MAX_EXPEDITION_BODIES: usize = 512;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Expeditions {
	/// The oldest first.
	pub expeditions: Vec<Expedition>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Expedition {
	pub id: String,
	/// In order, at least one. Only the last one can be without an end.
	pub parts: Vec<ExpeditionPart>,
	pub stops: Vec<ExpeditionStop>,
	/// By system address.
	#[serde(default)]
	pub systems: BTreeMap<u64, SystemEvidence>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExpeditionPart {
	pub started_at: i64,
	/// The last journal record that the server had received by then.
	pub after_sequence: u64,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub ended: Option<ExpeditionEnd>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExpeditionEnd {
	pub at: i64,
	pub sequence: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopKind {
	/// Something to survey.
	Lead,
	Fuel,
	Return,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExpeditionStop {
	pub kind: StopKind,
	/// Without one, such as for a place on the map, nothing can be matched.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub address: Option<u64>,
	pub name: String,
	pub position_ly: [f64; 3],
	/// What the plan said about it.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub note: Option<String>,
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub skipped: bool,
}

/// What the public catalog had about a system, from the start of the trip on.
///
/// A time that something was missing counts only if the catalog was known to be
/// complete then, so without one the start is unknown.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SystemEvidence {
	/// When the newest captured route of the trip that leads there was plotted.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub plotted_at: Option<i64>,
	/// From the comparison of a plotted route. Never replaced.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub before_plot: Option<BeforePlot>,
	/// The first check. Never replaced.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub baseline: Option<CatalogCheck>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub latest: Option<CatalogCheck>,
	/// The last check that did not find the system.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub absent_at: Option<i64>,
	/// Whether only plotted routes named it when it was first found.
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub found_route_only: bool,
	/// The newest report from there when it was first found.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub first_report_at: Option<i64>,
	/// The last check that did not find a number of bodies.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub no_total_at: Option<i64>,
	/// The newest report from there when a number of bodies was first found.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub total_report_at: Option<i64>,
	/// The stars and planets that the catalog has, by body ID.
	#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
	pub bodies: BTreeMap<u64, BodyEvidence>,
	/// It has more of them than are kept.
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub bodies_truncated: bool,
}

/// What a route that was plotted there showed about the time before the plot.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BeforePlot {
	pub plotted_at: i64,
	/// As the route comparison names it.
	pub class: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub uncertain_because: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogCheck {
	pub at: i64,
	/// When a whole dump of the galaxy was stored. Without one, what is missing from
	/// the catalog says nothing.
	pub dump_loaded_at: Option<i64>,
	/// None if the catalog did not have the system.
	pub known: Option<CatalogedSystem>,
}

impl CatalogCheck {
	/// Whether what this check did not find was missing from a whole catalog.
	#[must_use]
	pub fn is_complete(&self) -> bool {
		self.dump_loaded_at.is_some_and(|loaded| loaded <= self.at)
	}
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogedSystem {
	/// As the galaxy search names it.
	pub state: String,
	pub route_only: bool,
	pub updated_at: Option<i64>,
	pub reported_total: Option<i64>,
	pub cataloged: i64,
	pub lacking_detail: i64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BodyEvidence {
	/// The last check that did not find it. None if the first check found it, or if
	/// no check before could tell.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub absent_at: Option<i64>,
	/// The last check that found it without its class or a scan.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub lacking_at: Option<i64>,
	/// The game's time of its newest scan, at the first check that found it with its
	/// class and a scan. Later reports don't change it.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub scanned_at: Option<i64>,
}

impl Expeditions {
	#[must_use]
	pub fn valid(&self) -> bool {
		let mut ids = HashSet::new();
		let active = |own: &&Expedition| own.is_active();
		self.expeditions.len() <= MAX_EXPEDITIONS
			&& self.expeditions.iter().filter(active).count() <= 1
			&& self
				.expeditions
				.iter()
				.all(|own| ids.insert(&own.id) && own.valid())
	}
}

impl Expedition {
	#[must_use]
	pub fn is_active(&self) -> bool {
		self.parts.last().is_some_and(|part| part.ended.is_none())
	}

	/// When it was finished. None while it goes on.
	#[must_use]
	pub fn ended_at(&self) -> Option<i64> {
		self.parts.last()?.ended.map(|end| end.at)
	}

	fn valid(&self) -> bool {
		let last = self.parts.len().saturating_sub(1);
		(1..=64).contains(&self.id.len())
			&& (1..=MAX_EXPEDITION_PARTS).contains(&self.parts.len())
			&& self.parts[..last].iter().all(|part| part.ended.is_some())
			&& (1..=MAX_EXPEDITION_STOPS).contains(&self.stops.len())
			&& self.stops.iter().all(ExpeditionStop::valid)
			&& self.systems.len() <= MAX_EXPEDITION_SYSTEMS
			&& self.systems.values().all(SystemEvidence::valid)
	}
}

impl ExpeditionStop {
	#[must_use]
	pub fn valid(&self) -> bool {
		let text = |text: &str, most| text.len() <= most && !text.chars().any(char::is_control);
		!self.name.is_empty()
			&& text(&self.name, 256)
			&& self.note.as_ref().is_none_or(|note| text(note, 512))
			&& self
				.position_ly
				.iter()
				.all(|at| at.is_finite() && at.abs() <= 1e6)
	}
}

impl SystemEvidence {
	fn valid(&self) -> bool {
		self.bodies.len() <= MAX_EXPEDITION_BODIES
			&& [&self.baseline, &self.latest]
				.into_iter()
				.flatten()
				.filter_map(|check| check.known.as_ref())
				.all(|known| known.state.len() <= 32)
			&& self.before_plot.as_ref().is_none_or(|before| {
				before.class.len() <= 32
					&& before
						.uncertain_because
						.as_ref()
						.is_none_or(|doubt| doubt.len() <= 32)
			})
	}
}

impl std::fmt::Debug for Expeditions {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Expeditions")
			.field("expeditions", &self.expeditions.len())
			.finish_non_exhaustive()
	}
}

impl std::fmt::Debug for Expedition {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Expedition")
			.field("stops", &self.stops.len())
			.field("systems", &self.systems.len())
			.finish_non_exhaustive()
	}
}

impl std::fmt::Debug for ExpeditionStop {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("ExpeditionStop")
			.field("kind", &self.kind)
			.finish_non_exhaustive()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::{Value, json};

	fn stored() -> Value {
		json!({"expeditions": [{
			"id": "synthetic",
			"parts": [{"started_at": 100, "after_sequence": 7, "ended": {"at": 200, "sequence": 9}},
				{"started_at": 300, "after_sequence": 11}],
			"stops": [{"kind": "lead", "address": u64::MAX, "name": "Synthetic Reach", "position_ly": [1.5, 0.0, -2.0]}],
			"systems": {"18446744073709551615": {
				"baseline": {"at": 101, "dump_loaded_at": 90, "known": null},
				"absent_at": 101,
				"bodies": {"4": {"absent_at": 101, "scanned_at": 150}},
			}},
		}]})
	}

	fn read(value: Value) -> Option<Expeditions> {
		serde_json::from_value::<Expeditions>(value)
			.ok()
			.filter(Expeditions::valid)
	}

	#[test]
	fn what_is_kept_comes_back_unchanged() {
		let kept = read(stored()).unwrap();
		assert!(kept.expeditions[0].is_active());
		assert_eq!(kept.expeditions[0].ended_at(), None);
		assert_eq!(kept.expeditions[0].stops[0].address, Some(u64::MAX));
		assert!(
			kept.expeditions[0].systems[&u64::MAX]
				.baseline
				.as_ref()
				.unwrap()
				.is_complete()
		);
		let again = serde_json::to_value(&kept).unwrap();
		assert_eq!(read(again).unwrap().expeditions.len(), 1);
		let shown = format!(
			"{kept:?} {:?} {:?}",
			kept.expeditions[0], kept.expeditions[0].stops
		);
		assert!(!shown.contains("Synthetic") && !shown.contains("1844"));
	}

	#[test]
	fn what_breaks_a_rule_is_refused() {
		let broken: [fn(&mut Value); 9] = [
			|all| all["expeditions"][0]["stops"] = json!([]),
			|all| all["expeditions"][0]["parts"] = json!([]),
			|all| all["expeditions"][0]["parts"][0]["ended"] = Value::Null,
			|all| all["expeditions"][0]["stops"][0]["name"] = json!("a\nb"),
			|all| all["expeditions"][0]["stops"][0]["position_ly"][0] = json!(1e9),
			|all| all["expeditions"][0]["private_note"] = json!("unknown"),
			|all| {
				all["expeditions"][0]["systems"]["18446744073709551615"]["before_plot"] =
					json!({"plotted_at": 1, "class": "x".repeat(33)});
			},
			// The same trip twice.
			|all| {
				let mut twice = all["expeditions"][0].clone();
				twice["parts"][1]["ended"] = json!({"at": 400, "sequence": 12});
				all["expeditions"].as_array_mut().unwrap().push(twice);
			},
			// Two trips at once.
			|all| {
				let mut other = all["expeditions"][0].clone();
				other["id"] = json!("other");
				all["expeditions"].as_array_mut().unwrap().push(other);
			},
		];
		for (index, change) in broken.into_iter().enumerate() {
			let mut value = stored();
			change(&mut value);
			assert!(read(value).is_none(), "{index}");
		}
	}
}
