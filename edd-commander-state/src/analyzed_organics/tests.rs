//! Synthetic journals only.
use super::*;
use serde_json::json;

const STRATUM: &str = "$Codex_Ent_Stratum_Genus_Name;";
const BACTERIUM: &str = "$Codex_Ent_Bacterial_Genus_Name;";

fn scan(kind: &str, address: u64, body: u64, genus: &str) -> Value {
	json!({"timestamp": "2026-05-10T00:00:00Z", "event": "ScanOrganic", "ScanType": kind,
		"Genus": genus, "Genus_Localised": "Synthetic", "Species": "$Synthetic_Name;",
		"SystemAddress": address, "Body": body})
}

fn reduce(limits: Limits, events: &[Value]) -> AnalyzedOrganics {
	let mut organics = AnalyzedOrganics::with_limits(limits);
	for (event, sequence) in events.iter().zip(1..) {
		organics.apply(event, sequence);
	}
	organics
}

fn codes(symbols: &[&str]) -> BTreeSet<i16> {
	symbols
		.iter()
		.map(|symbol| BODY_SIGNAL.code(symbol).unwrap())
		.collect()
}

#[test]
fn only_analyses_count_and_sales_do_not_undo_them() {
	let organics = reduce(
		LIMITS,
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
	assert_eq!(
		*organics.bodies(),
		BTreeMap::from([((2, 5), codes(&[STRATUM]))])
	);
	assert!(!organics.analyses_may_be_missing());
}

#[test]
fn broken_or_unknown_analyses_are_counted_and_not_kept() {
	let mut no_body = scan("Analyse", 2, 5, STRATUM);
	no_body["Body"] = json!(null);
	let organics = reduce(
		LIMITS,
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
	assert!(organics.bodies().is_empty());
	let expected = Omissions {
		invalid_events: 3,
		unknown_genera: 2,
		out_of_range: 2,
		..Omissions::default()
	};
	assert_eq!(organics.omissions(), expected);
	assert!(organics.analyses_may_be_missing());
}

#[test]
fn a_reset_forgets_everything_but_the_limits() {
	let limits = Limits { bodies: 1 };
	for kind in ["ClearSavedGame", "NewCommander"] {
		let mut organics = reduce(limits, &[scan("Analyse", 2, 5, STRATUM)]);
		organics.unreadable_line(2);
		assert_eq!(organics.omissions().unreadable_lines, 1);
		assert!(organics.analyses_may_be_missing());
		organics.apply(&json!({"event": kind}), 3);
		assert_eq!(organics, AnalyzedOrganics::with_limits(limits), "{kind}");
	}
}

#[test]
fn a_known_body_takes_another_genus_when_the_limit_is_reached() {
	let organics = reduce(
		Limits { bodies: 1 },
		&[
			scan("Analyse", 1, 1, STRATUM),
			scan("Analyse", 2, 1, STRATUM),
			scan("Analyse", 1, 1, BACTERIUM),
		],
	);
	assert_eq!(
		*organics.bodies(),
		BTreeMap::from([((1, 1), codes(&[STRATUM, BACTERIUM]))])
	);
	assert_eq!(organics.omissions().bodies, 1);
	assert!(organics.analyses_may_be_missing());
}
