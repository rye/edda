//! How the bodies in the catalog compare with the number that somebody reported.
//!
//! A discovery scan reports how many stars, planets and moons a system has. Which
//! ones those are comes from other scans, so the two can disagree. This is about
//! public reports. What the commander has surveyed is another question.
use super::survey::{UNMAPPED, footfall_lead};
use serde::{Deserialize, Serialize};

/// What the catalog knows about the bodies of a system. Every system is in
/// exactly one of these states. Moons count as planets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CatalogState {
	/// No report has a time at which somebody was in the system. Most such systems
	/// are known only from plotted routes, and `route_only` says so. Somebody may
	/// have been there without reporting it.
	Undated,
	/// Somebody reported from the system, but not how many bodies it has. Perhaps no body is
	/// cataloged either.
	NoTotal,
	/// The reported total is 0, and no star or planet is cataloged.
	ZeroTotal,
	/// The reported total is above the number of cataloged stars and planets.
	MissingBodies,
	/// The reported total equals the number of cataloged stars and planets. Some of
	/// them can still lack details.
	CountMatches,
	/// More stars and planets are cataloged than the reported total.
	Inconsistent,
}

impl CatalogState {
	const ALL: [Self; 6] = [
		Self::Undated,
		Self::NoTotal,
		Self::ZeroTotal,
		Self::MissingBodies,
		Self::CountMatches,
		Self::Inconsistent,
	];

	/// The name in requests and answers.
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Undated => "undated",
			Self::NoTotal => "no_total",
			Self::ZeroTotal => "zero_total",
			Self::MissingBodies => "missing_bodies",
			Self::CountMatches => "count_matches",
			Self::Inconsistent => "inconsistent",
		}
	}

	/// SQL that is true for a row `s` of `galaxy.system` in this state. `cataloged`
	/// is SQL for its number of stars and planets, and comes last because it can be
	/// a query.
	fn condition(self, s: &str, cataloged: &str) -> String {
		let counted = match self {
			Self::Undated => return format!("{s}.updated_at IS NULL"),
			Self::NoTotal => {
				return format!("({s}.updated_at IS NOT NULL AND {s}.body_count IS NULL)");
			}
			Self::ZeroTotal => format!("{s}.body_count = 0 AND {cataloged} = 0"),
			Self::MissingBodies => {
				format!("{s}.body_count > 0 AND {s}.body_count > {cataloged}")
			}
			Self::CountMatches => format!("{s}.body_count > 0 AND {s}.body_count = {cataloged}"),
			Self::Inconsistent => format!("{s}.body_count < {cataloged}"),
		};
		format!("({s}.updated_at IS NOT NULL AND {counted})")
	}
}

/// SQL that is true for a row `s` of `galaxy.system` in any of the states.
///
/// Barycenters have rows of their own and are not counted. Rings and belts are in
/// `galaxy.ring`, and the clusters of a belt are not stored. A row without a kind
/// has only signals, and nobody said whether it is a planet.
pub(super) fn any_of(states: &[CatalogState], s: &str) -> String {
	let cataloged = format!(
		"(SELECT count(*) FROM galaxy.body AS k WHERE k.system_address = {s}.address AND k.kind IN (2, 3))"
	);
	// Bound the generated SQL even if a caller repeats a state.
	let conditions: Vec<_> = CatalogState::ALL
		.iter()
		.filter(|state| states.contains(state))
		.map(|state| state.condition(s, &cataloged))
		.collect();
	format!("({})", conditions.join(" OR "))
}

/// SQL for a JSON object with the state of a row `s` of `galaxy.system` and what
/// it follows from.
///
/// The schema has no time for `body_count`: a newer report without a total keeps
/// the older one. So the object has only the times of the scans and claims.
pub(crate) fn evidence(s: &str) -> String {
	let states = CatalogState::ALL.iter().fold(String::new(), |list, state| {
		let condition = state.condition(s, "k.cataloged");
		format!("{list} WHEN {condition} THEN '{}'", state.as_str())
	});
	let missing = CatalogState::MissingBodies.condition(s, "k.cataloged");
	let lead = footfall_lead();
	format!(
		"(SELECT jsonb_build_object(
				'state', CASE{states} END,
				'reported_total', {s}.body_count,
				'cataloged', k.cataloged,
				'stars', k.stars,
				'planets', k.cataloged - k.stars,
				'gap', CASE WHEN {missing} THEN {s}.body_count - k.cataloged END,
				'no_record_at_least', CASE WHEN {missing}
					THEN greatest({s}.body_count - k.cataloged - k.unknown_kind, 0) END,
				'lacking_detail', k.lacking_detail,
				'unknown_kind', k.unknown_kind,
				'route_only', {s}.updated_at IS NULL AND k.rows = 0
					AND num_nonnulls({s}.society_at, {s}.factions_at, {s}.power_at, {s}.population, {s}.body_count) = 0
					AND NOT EXISTS (SELECT FROM galaxy.station AS h WHERE h.system_address = {s}.address),
				'newest_scan_at', k.newest_scan_at,
				'oldest_scan_at', k.oldest_scan_at,
				'unmapped', k.unmapped,
				'footfalls', CASE WHEN {s}.population > 0 THEN NULL ELSE k.footfalls END,
				'oldest_claim_at', k.oldest_claim_at)
			FROM (SELECT count(*) AS rows,
					count(*) FILTER (WHERE b.kind IN (2, 3)) AS cataloged,
					count(*) FILTER (WHERE b.kind = 2) AS stars,
					count(*) FILTER (WHERE b.kind IN (2, 3)
						AND (b.class IS NULL OR b.scanned_at IS NULL)) AS lacking_detail,
					count(*) FILTER (WHERE b.kind IS NULL) AS unknown_kind,
					max(b.scanned_at) FILTER (WHERE b.kind IN (2, 3)) AS newest_scan_at,
					min(b.scanned_at) FILTER (WHERE b.kind IN (2, 3)) AS oldest_scan_at,
					count(*) FILTER (WHERE {UNMAPPED}) AS unmapped,
					count(*) FILTER (WHERE {lead}) AS footfalls,
					min(c.observed_at) FILTER (WHERE b.kind = 3) AS oldest_claim_at
				FROM galaxy.body AS b
				LEFT JOIN galaxy.body_claim AS c USING (system_address, body_id)
				WHERE b.system_address = {s}.address) AS k)"
	)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::SystemSearch;
	use serde_json::json;

	#[test]
	fn states_have_the_names_that_clients_send() {
		for state in CatalogState::ALL {
			assert_eq!(json!(state), state.as_str());
		}
		let states = json!({"catalog": ["undated", "no_total", "missing_bodies"]});
		let search: SystemSearch = serde_json::from_value(states.clone()).unwrap();
		assert_eq!(json!(search.catalog), states["catalog"]);
		serde_json::from_value::<SystemSearch>(json!({"catalog": ["unvisited"]})).unwrap_err();
		// A request from before the filter stays as it was.
		assert!(json!(SystemSearch::default()).get("catalog").is_none());
	}

	#[test]
	fn a_search_counts_bodies_only_if_the_state_depends_on_them() {
		for (state, counts) in [
			(CatalogState::Undated, false),
			(CatalogState::NoTotal, false),
			(CatalogState::MissingBodies, true),
		] {
			assert_eq!(any_of(&[state], "s").contains("galaxy.body"), counts);
			assert_eq!(any_of(&[state; 100], "s"), any_of(&[state], "s"));
		}
	}
}
