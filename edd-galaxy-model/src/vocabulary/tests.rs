use super::*;
use std::collections::HashSet;

#[test]
fn codes_names_and_spellings_are_unambiguous() {
	let names: HashSet<_> = ALL.iter().map(|vocabulary| vocabulary.name).collect();
	assert_eq!(names.len(), ALL.len());
	for vocabulary in ALL {
		let mut spellings = HashMap::new();
		for term in vocabulary.terms() {
			assert!((0..FIRST_NEW_CODE).contains(&term.code));
			for spelling in std::iter::once(&term.name).chain(&term.aliases) {
				let earlier = spellings.insert(spelling_key(spelling), term.code);
				assert!(
					earlier.is_none_or(|code| code == term.code),
					"{} {spelling}",
					vocabulary.name
				);
				assert_eq!(
					vocabulary.read(spelling),
					Some(Code::Known(term.code)),
					"{} {spelling}",
					vocabulary.name
				);
			}
			assert_eq!(vocabulary.name_of(term.code), Some(&*term.name));
		}
		assert!(vocabulary.terms().is_sorted_by(|a, b| a.code < b.code));
	}
}

#[test]
fn both_sources_spell_the_same_value() {
	for (vocabulary, journal, dump) in [
		(&ECONOMY, "$economy_HighTech;", "High Tech"),
		(&ECONOMY, "$economy_Agri;", "Agriculture"),
		(&GOVERNMENT, "$government_PrisonColony;", "Prison Colony"),
		(&SECURITY, "$SYSTEM_SECURITY_low;", "Low"),
		(&SECURITY, "$GAlAXY_MAP_INFO_state_anarchy;", "Anarchy"),
		(
			&BODY_CLASS,
			"Sudarsky class IV gas giant",
			"Class IV gas giant",
		),
		(&BODY_CLASS, "K_OrangeGiant", "K (Yellow-Orange giant) Star"),
		(
			&ATMOSPHERE,
			"hot thick sulfur dioxide atmosphere",
			"Hot thick Sulphur dioxide",
		),
		(&ATMOSPHERE, "thin neon rich atmosphere", "Thin Neon-rich"),
		(
			&VOLCANISM,
			"minor silicate vapour geysers volcanism",
			"Minor Silicate Vapour Geysers",
		),
		(&RESERVE, "PristineResources", "Pristine"),
		(&RING_CLASS, "eRingClass_Metalic", "Metallic"),
		(&BODY_SIGNAL, "tritium", "Tritium"),
		(&STATION_TYPE, "CraterOutpost", "Planetary Outpost"),
		// A colonization ship has this type too. Only its services say what it is.
		(&STATION_TYPE, "SurfaceStation", "Planetary Outpost"),
		(
			&STATION_SERVICE,
			"colonisationcontribution",
			"Construction Services",
		),
		(
			&STATION_SERVICE,
			"registeringcolonisation",
			"System Colonisation",
		),
		(&FACTION_STATE, "$FactionState_boom;", "Boom"),
	] {
		let code = vocabulary.code(dump);
		assert!(code.is_some(), "{dump}");
		assert_eq!(vocabulary.code(journal), code, "{journal}");
	}
}

#[test]
fn a_blank_is_absent_and_an_unfamiliar_value_is_kept() {
	assert_eq!(ECONOMY.read(" "), None);
	assert_eq!(
		ECONOMY.read("$economy_;"),
		Some(Code::New("$economy_;".into()))
	);
	assert_eq!(ECONOMY.read(" Piracy "), Some(Code::New("Piracy".into())));
	assert_eq!(ECONOMY.code("None"), Some(0));
	assert_eq!(ECONOMY.name_of(FIRST_NEW_CODE), None);
}
