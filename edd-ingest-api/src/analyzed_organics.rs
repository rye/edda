//! The genera this commander analyzed on each body, from their own
//! `ScanOrganic` journal events with `ScanType` `Analyse`, for the body
//! search's `hide_completed`.
//!
//! `Log` and `Sample` are unfinished steps and count for nothing. Selling the
//! data, or losing it, does not undo an analysis, so neither changes the index.
//! It stays in memory, rebuilt from the processed journal prefix like the other
//! read models, and forgets everything at `ClearSavedGame` or `NewCommander`.
//! Nothing of it is written to the public galaxy tables; only body keys and
//! genus codes reach a galaxy query, as bound parameters.
use edd_galaxy_model::{address::SystemAddress, vocabulary::BODY_SIGNAL};
use edd_galaxy_search::{AnalyzedGenera, MAX_ANALYZED_BODIES};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Bodies kept. A search binds at most this many.
pub(crate) const MAX_BODIES: usize = MAX_ANALYZED_BODIES;

/// Counts over the whole journal since the last reset. Each is an analysis that
/// may be missing here, so a body it was on is not hidden.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Omissions {
	/// Analyses without a readable `SystemAddress`, `Body` or `Genus`.
	invalid_events: u64,
	/// Genera that the galaxy vocabulary does not know.
	unknown_genera: u64,
	/// System addresses or body IDs that no galaxy body can have.
	out_of_range: u64,
	/// Bodies left out because the bound was full.
	bodies: u64,
	/// Journal lines that could not be read as an event.
	unreadable_lines: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AnalyzedOrganics {
	bodies: BTreeMap<(i64, i16), BTreeSet<i16>>,
	/// The latest record that may have held an analysis which is missing here.
	missed: Option<u64>,
	omissions: Omissions,
}

impl AnalyzedOrganics {
	/// Applies one journal event. Other kinds change nothing.
	pub(crate) fn apply(&mut self, event: &Value, sequence: u64) {
		match event["event"].as_str() {
			Some("ScanOrganic") => match event["ScanType"].as_str() {
				Some("Analyse") => self.analyse(event, sequence),
				Some("Log" | "Sample") => {}
				_ => {
					self.omissions.invalid_events += 1;
					self.missed = Some(sequence);
				}
			},
			// Another commander, or the same one starting over, analyzed nothing yet.
			Some("ClearSavedGame" | "NewCommander") => *self = Self::default(),
			Some(_) => {}
			None => self.unreadable_line(sequence),
		}
	}

	/// Counts a journal line that holds no readable event. It may have been an
	/// analysis.
	pub(crate) fn unreadable_line(&mut self, sequence: u64) {
		self.omissions.unreadable_lines += 1;
		self.missed = Some(sequence);
	}

	fn analyse(&mut self, event: &Value, sequence: u64) {
		let (Some(address), Some(body), Some(genus)) = (
			event["SystemAddress"].as_u64(),
			event["Body"].as_u64(),
			event["Genus"]
				.as_str()
				.filter(|text| !text.trim().is_empty()),
		) else {
			self.omissions.invalid_events += 1;
			self.missed = Some(sequence);
			return;
		};
		let (Some(address), Ok(body)) = (SystemAddress::new(address), i16::try_from(body)) else {
			self.omissions.out_of_range += 1;
			self.missed = Some(sequence);
			return;
		};
		// BODY_SIGNAL also names minerals and signal kinds. Only 101–199 are genera.
		let Some(genus @ 101..=199) = BODY_SIGNAL.code(genus) else {
			self.omissions.unknown_genera += 1;
			self.missed = Some(sequence);
			return;
		};
		let key = (address.to_i64(), body);
		if !self.bodies.contains_key(&key) && self.bodies.len() >= MAX_BODIES {
			self.omissions.bodies += 1;
			self.missed = Some(sequence);
			return;
		}
		self.bodies.entry(key).or_default().insert(genus);
	}

	/// The analyses, for a body search, with how far they go.
	pub(crate) fn genera(&self, processed: u64, received: u64, gap: bool) -> AnalyzedGenera {
		AnalyzedGenera {
			bodies: self.bodies.clone(),
			coverage: json!({
				"source": "this commander's ScanOrganic Analyse journal events since the last reset",
				"bodies": self.bodies.len(),
				"processed_through": processed.to_string(),
				"received_through": received.to_string(),
				"transport_gap": gap,
				"analyses_may_be_missing": gap || processed < received || self.missed.is_some(),
				"omitted": self.omissions,
				"limits": {"bodies": MAX_BODIES},
				"caveat": "A body is left out only when this commander analyzed every genus that public surface scans list for it. Bodies that list no genus stay in, and so do bodies whose analyses are missing here. A genus the scans have not reported can still be there.",
			}),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const STRATUM: &str = "$Codex_Ent_Stratum_Genus_Name;";
	const BACTERIUM: &str = "$Codex_Ent_Bacterial_Genus_Name;";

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
		let analyzed = index.genera(7, 7, false);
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
		let analyzed = index.genera(7, 7, false);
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
		let pending = index.genera(3, 5, false);
		assert_eq!(pending.coverage["analyses_may_be_missing"], true);
		let gap = index.genera(3, 5, true);
		assert_eq!(gap.bodies.len(), 1);
		assert_eq!(gap.coverage["transport_gap"], true);
		assert_eq!(gap.coverage["analyses_may_be_missing"], true);
		index.unreadable_line(6);
		let unreadable = index.genera(6, 6, false);
		assert_eq!(unreadable.coverage["omitted"]["unreadable_lines"], 1);
		assert_eq!(unreadable.coverage["analyses_may_be_missing"], true);
		index.apply(&json!({"event": "NewCommander", "Name": "Other"}), 7);
		assert!(index.genera(7, 7, false).bodies.is_empty());
	}

	#[test]
	fn the_index_is_bounded() {
		let mut index = AnalyzedOrganics::default();
		let events: Vec<_> = (0..=MAX_BODIES as u64)
			.map(|system| scan("Analyse", system + 1, 1, STRATUM))
			.collect();
		apply(&mut index, &events);
		// A known body still takes another genus.
		index.apply(&scan("Analyse", 1, 1, BACTERIUM), u64::MAX);
		let analyzed = index.genera(1, 1, false);
		assert_eq!(analyzed.bodies.len(), MAX_BODIES);
		assert_eq!(analyzed.bodies[&(1, 1)].len(), 2);
		assert_eq!(analyzed.coverage["omitted"]["bodies"], 1);
		assert_eq!(analyzed.coverage["analyses_may_be_missing"], true);
		assert_eq!(analyzed.coverage["limits"]["bodies"], MAX_BODIES);
	}
}
