//! The genera this commander analyzed on each body, as the body search's
//! `hide_completed` reads them.
//!
//! Nothing of it is written to the public galaxy tables; only body keys and
//! genus codes reach a galaxy query, as bound parameters.
use crate::read_models::Position;
use edd_commander_state::analyzed_organics::{AnalyzedOrganics, LIMITS};
use edd_galaxy_search::{AnalyzedGenera, MAX_ANALYZED_BODIES};
use serde_json::json;

// A search binds every body kept.
const _: () = assert!(LIMITS.bodies <= MAX_ANALYZED_BODIES);

/// The analyses, for a body search, with how far they go.
pub(crate) fn genera(data: &AnalyzedOrganics, position: Position) -> AnalyzedGenera {
	let bodies = data.bodies().clone();
	AnalyzedGenera {
		coverage: json!({
			"source": "this commander's ScanOrganic Analyse journal events since the last reset",
			"bodies": bodies.len(),
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"analyses_may_be_missing": position.is_behind() || data.analyses_may_be_missing(),
			"omitted": data.omissions(),
			"limits": {"bodies": data.limits().bodies},
			"caveat": "A body is left out only when this commander analyzed every genus that public surface scans list for it. Bodies that list no genus stay in, and so do bodies whose analyses are missing here. A genus the scans have not reported can still be there.",
		}),
		bodies,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use edd_galaxy_model::vocabulary::BODY_SIGNAL;
	use serde_json::Value;
	use std::collections::{BTreeMap, BTreeSet};

	const STRATUM: &str = "$Codex_Ent_Stratum_Genus_Name;";
	const BACTERIUM: &str = "$Codex_Ent_Bacterial_Genus_Name;";

	fn read(index: &AnalyzedOrganics, processed: u64, received: u64, gap: bool) -> AnalyzedGenera {
		genera(index, Position::at(processed, received, gap))
	}

	fn scan(kind: &str, address: u64, body: u64, genus: &str) -> Value {
		json!({"timestamp": "2026-05-10T00:00:00Z", "event": "ScanOrganic", "ScanType": kind,
			"Genus": genus, "Genus_Localised": "Synthetic", "Species": "$Synthetic_Name;",
			"SystemAddress": address, "Body": body})
	}

	fn apply(index: &mut AnalyzedOrganics, events: &[Value]) {
		for (sequence, event) in events.iter().enumerate() {
			index.apply(event, sequence as u64 + 1);
		}
	}

	fn code(symbol: &str) -> i16 {
		BODY_SIGNAL.code(symbol).unwrap()
	}

	#[test]
	fn only_analyses_count_and_sales_do_not_undo_them() {
		let mut index = AnalyzedOrganics::default();
		apply(
			&mut index,
			&[
				scan("Log", 2, 5, BACTERIUM),
				scan("Sample", 2, 5, BACTERIUM),
				scan("Analyse", 2, 5, STRATUM),
				scan("Analyse", 2, 5, STRATUM),
				scan("Log", 2, 6, STRATUM),
				json!({"event": "SellOrganicData", "BioData": [{"Genus": STRATUM}]}),
				json!({"event": "Died"}),
			],
		);
		let analyzed = read(&index, 7, 7, false);
		assert_eq!(
			analyzed.bodies,
			BTreeMap::from([((2, 5), BTreeSet::from([code(STRATUM)]))])
		);
		assert_eq!(analyzed.coverage["analyses_may_be_missing"], false);
		assert_eq!(analyzed.coverage["bodies"], 1);
	}

	#[test]
	fn broken_or_unknown_analyses_are_counted_and_hide_nothing() {
		let mut index = AnalyzedOrganics::default();
		let mut no_body = scan("Analyse", 2, 5, STRATUM);
		no_body["Body"] = json!(null);
		apply(
			&mut index,
			&[
				no_body,
				scan("Unrecognized", 2, 5, STRATUM),
				scan("Analyse", 2, 5, "platinum"),
				scan("Analyse", 2, 5, ""),
				scan("Analyse", 2, 5, "$Codex_Ent_Synthetic_Genus_Name;"),
				scan("Analyse", 2, 40_000, STRATUM),
				scan("Analyse", u64::MAX, 5, STRATUM),
			],
		);
		let analyzed = read(&index, 7, 7, false);
		assert!(analyzed.bodies.is_empty());
		let omitted = &analyzed.coverage["omitted"];
		assert_eq!(omitted["invalid_events"], 3);
		assert_eq!(omitted["unknown_genera"], 2);
		assert_eq!(omitted["out_of_range"], 2);
		assert_eq!(analyzed.coverage["analyses_may_be_missing"], true);
	}

	#[test]
	fn a_reset_forgets_and_gaps_are_reported() {
		let mut index = AnalyzedOrganics::default();
		apply(
			&mut index,
			&[
				scan("Analyse", 2, 5, STRATUM),
				json!({"event": "ClearSavedGame", "Name": "Synthetic"}),
			],
		);
		assert_eq!(index, AnalyzedOrganics::default(), "nothing of before");
		index.apply(&scan("Analyse", 2, 5, STRATUM), 3);
		let pending = read(&index, 3, 5, false);
		assert_eq!(pending.coverage["analyses_may_be_missing"], true);
		let gap = read(&index, 3, 5, true);
		assert_eq!(gap.bodies.len(), 1);
		assert_eq!(gap.coverage["transport_gap"], true);
		assert_eq!(gap.coverage["analyses_may_be_missing"], true);
		index.unreadable_line(6);
		let unreadable = read(&index, 6, 6, false);
		assert_eq!(unreadable.coverage["omitted"]["unreadable_lines"], 1);
		assert_eq!(unreadable.coverage["analyses_may_be_missing"], true);
		index.apply(&json!({"event": "NewCommander", "Name": "Other"}), 7);
		assert!(read(&index, 7, 7, false).bodies.is_empty());
	}

	#[test]
	fn the_index_is_bounded() {
		let mut index = AnalyzedOrganics::default();
		let events: Vec<_> = (0..=LIMITS.bodies as u64)
			.map(|system| scan("Analyse", system + 1, 1, STRATUM))
			.collect();
		apply(&mut index, &events);
		// A known body still takes another genus.
		index.apply(&scan("Analyse", 1, 1, BACTERIUM), u64::MAX);
		let analyzed = read(&index, 1, 1, false);
		assert_eq!(analyzed.bodies.len(), LIMITS.bodies);
		assert_eq!(analyzed.bodies[&(1, 1)].len(), 2);
		assert_eq!(analyzed.coverage["omitted"]["bodies"], 1);
		assert_eq!(analyzed.coverage["analyses_may_be_missing"], true);
		assert_eq!(analyzed.coverage["limits"]["bodies"], LIMITS.bodies);
	}
}
