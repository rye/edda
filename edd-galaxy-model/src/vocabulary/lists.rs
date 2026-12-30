//! The vocabularies. A code is stored in databases, so it is never reused or
//! given another meaning.
use super::{Term, Vocabulary};
use crate::{
	catalog,
	report::{GASES, MATERIALS},
};

/// Every vocabulary, for stores that keep a table of codes.
pub static ALL: &[&Vocabulary] = &[
	&COMMODITY,
	&MODULE,
	&SHIP,
	&ONFOOT_MATERIAL,
	&ALLEGIANCE,
	&GOVERNMENT,
	&ECONOMY,
	&SECURITY,
	&BODY_CLASS,
	&LUMINOSITY,
	&TERRAFORMING,
	&RESERVE,
	&RING_CLASS,
	&BODY_SIGNAL,
	&STATION_TYPE,
	&STATION_SERVICE,
	&STATION_STATE,
	&DOCKING_ACCESS,
	&FACTION_STATE,
	&HAPPINESS,
	&POWER,
	&POWER_STATE,
	&CONFLICT_TYPE,
	&CONFLICT_STATUS,
	&SYSTEM_SIGNAL,
	&ATMOSPHERE,
	&VOLCANISM,
	&CODEX_REGION,
];

type Entry = (i16, &'static str, &'static [&'static str]);

fn list(entries: &[Entry]) -> Vec<Term> {
	entries
		.iter()
		.map(|&(code, name, aliases)| Term {
			code,
			name: name.into(),
			aliases: aliases.iter().map(|&alias| alias.into()).collect(),
		})
		.collect()
}

/// The superpower or group that a system, station or faction belongs to.
pub static ALLEGIANCE: Vocabulary = Vocabulary::new("allegiance", &["allegiance"], || {
	list(&[
		(0, "none", &[]),
		(1, "alliance", &[]),
		(2, "empire", &[]),
		(3, "federation", &[]),
		(4, "independent", &[]),
		(5, "pilots_federation", &[]),
		(6, "guardian", &[]),
		(7, "thargoid", &[]),
		(8, "frontline_solutions", &[]),
	])
});

/// How a system, station or faction is governed.
pub static GOVERNMENT: Vocabulary = Vocabulary::new("government", &["government"], || {
	list(&[
		(0, "none", &[]),
		(1, "anarchy", &[]),
		(2, "communism", &[]),
		(3, "confederacy", &[]),
		(4, "cooperative", &[]),
		(5, "corporate", &[]),
		(6, "democracy", &[]),
		(7, "dictatorship", &[]),
		(8, "feudal", &[]),
		(9, "patronage", &[]),
		(10, "prison", &[]),
		(11, "prison_colony", &[]),
		(12, "theocracy", &[]),
		(13, "engineer", &[]),
		(14, "private_ownership", &["carrier"]),
		(15, "megaconstruction", &[]),
	])
});

/// What a system or station lives on.
pub static ECONOMY: Vocabulary = Vocabulary::new("economy", &["economy"], || {
	list(&[
		(0, "none", &[]),
		(1, "agriculture", &["agri"]),
		(2, "colony", &[]),
		(3, "extraction", &[]),
		(4, "high_tech", &[]),
		(5, "industrial", &[]),
		(6, "military", &[]),
		(7, "refinery", &[]),
		(8, "service", &[]),
		(9, "terraforming", &[]),
		(10, "tourism", &[]),
		(11, "prison", &[]),
		(12, "private_enterprise", &["carrier"]),
		(13, "rescue", &[]),
	])
});

/// How well a system is policed.
pub static SECURITY: Vocabulary = Vocabulary::new(
	"security",
	&["systemsecurity", "galaxymapinfostate", "galaxymapsecurity"],
	|| {
		list(&[
			(0, "anarchy", &[]),
			(1, "lawless", &[]),
			(2, "low", &["low_criminal"]),
			(3, "medium", &["medium_criminal"]),
			(4, "high", &["high_criminal"]),
		])
	},
);

/// The class of a star (1 to 99) or planet (101 to 199). Stars keep the letters that astronomers use.
pub static BODY_CLASS: Vocabulary = Vocabulary::new("body_class", &[], || {
	list(&[
		(1, "O", &["O (Blue-White) Star"]),
		(2, "B", &["B (Blue-White) Star"]),
		(3, "A", &["A (Blue-White) Star"]),
		(4, "F", &["F (White) Star"]),
		(5, "G", &["G (White-Yellow) Star"]),
		(6, "K", &["K (Yellow-Orange) Star"]),
		(7, "M", &["M (Red dwarf) Star"]),
		(8, "L", &["L (Brown dwarf) Star"]),
		(9, "T", &["T (Brown dwarf) Star"]),
		(10, "Y", &["Y (Brown dwarf) Star"]),
		(
			11,
			"B_supergiant",
			&["B_BlueWhiteSuperGiant", "B (Blue-White super giant) Star"],
		),
		(
			12,
			"A_supergiant",
			&["A_BlueWhiteSuperGiant", "A (Blue-White super giant) Star"],
		),
		(
			13,
			"F_supergiant",
			&["F_WhiteSuperGiant", "F (White super giant) Star"],
		),
		(
			14,
			"G_supergiant",
			&["G_WhiteSuperGiant", "G (White-Yellow super giant) Star"],
		),
		(
			15,
			"K_giant",
			&["K_OrangeGiant", "K (Yellow-Orange giant) Star"],
		),
		(16, "M_giant", &["M_RedGiant", "M (Red giant) Star"]),
		(
			17,
			"M_supergiant",
			&["M_RedSuperGiant", "M (Red super giant) Star"],
		),
		(18, "TTS", &["T Tauri Star"]),
		(19, "AeBe", &["Herbig Ae/Be Star"]),
		(20, "W", &["Wolf-Rayet Star"]),
		(21, "WN", &["Wolf-Rayet N Star"]),
		(22, "WNC", &["Wolf-Rayet NC Star"]),
		(23, "WC", &["Wolf-Rayet C Star"]),
		(24, "WO", &["Wolf-Rayet O Star"]),
		(25, "C", &["C Star"]),
		(26, "CN", &["CN Star"]),
		(27, "CJ", &["CJ Star"]),
		(28, "CH", &["CH Star"]),
		(29, "CHd", &["CHd Star"]),
		(30, "CS", &["CS Star"]),
		(31, "MS", &["MS-type Star"]),
		(32, "S", &["S-type Star"]),
		(40, "D", &["White Dwarf (D) Star"]),
		(41, "DA", &["White Dwarf (DA) Star"]),
		(42, "DAB", &["White Dwarf (DAB) Star"]),
		(43, "DAO", &["White Dwarf (DAO) Star"]),
		(44, "DAZ", &["White Dwarf (DAZ) Star"]),
		(45, "DAV", &["White Dwarf (DAV) Star"]),
		(46, "DB", &["White Dwarf (DB) Star"]),
		(47, "DBZ", &["White Dwarf (DBZ) Star"]),
		(48, "DBV", &["White Dwarf (DBV) Star"]),
		(49, "DO", &["White Dwarf (DO) Star"]),
		(50, "DOV", &["White Dwarf (DOV) Star"]),
		(51, "DQ", &["White Dwarf (DQ) Star"]),
		(52, "DC", &["White Dwarf (DC) Star"]),
		(53, "DCV", &["White Dwarf (DCV) Star"]),
		(54, "DX", &["White Dwarf (DX) Star"]),
		(60, "neutron_star", &["N"]),
		(61, "black_hole", &["H"]),
		(62, "supermassive_black_hole", &[]),
		(63, "exotic", &["X"]),
		(64, "rogue_planet", &[]),
		(65, "nebula", &[]),
		(66, "stellar_remnant_nebula", &[]),
		(101, "metal_rich", &["Metal rich body"]),
		(
			102,
			"high_metal_content",
			&["High metal content body", "High metal content world"],
		),
		(103, "rocky", &["Rocky body"]),
		(104, "rocky_ice", &["Rocky ice body", "Rocky ice world"]),
		(105, "icy", &["Icy body"]),
		(106, "earth_like", &["Earthlike body", "Earth-like world"]),
		(107, "water_world", &[]),
		(108, "ammonia_world", &[]),
		(109, "water_giant", &[]),
		(110, "water_giant_with_life", &[]),
		(
			111,
			"gas_giant_with_water_life",
			&["Gas giant with water based life"],
		),
		(
			112,
			"gas_giant_with_ammonia_life",
			&["Gas giant with ammonia based life"],
		),
		(
			113,
			"gas_giant_class_1",
			&["Sudarsky class I gas giant", "Class I gas giant"],
		),
		(
			114,
			"gas_giant_class_2",
			&["Sudarsky class II gas giant", "Class II gas giant"],
		),
		(
			115,
			"gas_giant_class_3",
			&["Sudarsky class III gas giant", "Class III gas giant"],
		),
		(
			116,
			"gas_giant_class_4",
			&["Sudarsky class IV gas giant", "Class IV gas giant"],
		),
		(
			117,
			"gas_giant_class_5",
			&["Sudarsky class V gas giant", "Class V gas giant"],
		),
		(118, "helium_rich_gas_giant", &[]),
		(119, "helium_gas_giant", &[]),
	])
});

/// The luminosity class of a star.
pub static LUMINOSITY: Vocabulary = Vocabulary::new("luminosity", &[], || {
	list(&[
		(1, "O", &[]),
		(2, "I", &[]),
		(3, "Ia0", &[]),
		(4, "Ia", &[]),
		(5, "Iab", &[]),
		(6, "Ib", &[]),
		(7, "II", &[]),
		(8, "IIa", &[]),
		(9, "IIab", &[]),
		(10, "IIb", &[]),
		(11, "III", &[]),
		(12, "IIIa", &[]),
		(13, "IIIab", &[]),
		(14, "IIIb", &[]),
		(15, "IV", &[]),
		(16, "IVa", &[]),
		(17, "IVab", &[]),
		(18, "IVb", &[]),
		(19, "V", &[]),
		(20, "Va", &[]),
		(21, "Vab", &[]),
		(22, "Vb", &[]),
		(23, "Vz", &[]),
		(24, "VI", &[]),
		(25, "VII", &[]),
	])
});

/// Whether a planet can be or was made habitable.
pub static TERRAFORMING: Vocabulary = Vocabulary::new("terraforming", &[], || {
	list(&[
		(0, "none", &["Not terraformable"]),
		(1, "terraformable", &[]),
		(2, "terraforming", &[]),
		(3, "terraformed", &[]),
	])
});

/// How much the rings of a body still hold. A higher code is more.
pub static RESERVE: Vocabulary = Vocabulary::new("reserve", &[], || {
	list(&[
		(1, "depleted", &["depleted resources"]),
		(2, "low", &["low resources"]),
		(3, "common", &["common resources"]),
		(4, "major", &["major resources"]),
		(5, "pristine", &["pristine resources"]),
	])
});

/// What a ring or belt consists of.
pub static RING_CLASS: Vocabulary = Vocabulary::new("ring_class", &["eringclass"], || {
	list(&[
		(1, "icy", &[]),
		(2, "metallic", &["metalic"]),
		(3, "metal_rich", &[]),
		(4, "rocky", &[]),
	])
});

/// What a surface scan finds on a body or ring: a kind of signal (1 to 19), the mineral of a hotspot (20 to 99) or a genus of life (101 to 199).
pub static BODY_SIGNAL: Vocabulary = Vocabulary::new("body_signal", &["saasignaltype"], || {
	list(&[
		(1, "biological", &[]),
		(2, "geological", &[]),
		(3, "human", &[]),
		(4, "guardian", &[]),
		(5, "thargoid", &[]),
		(6, "other", &[]),
		(7, "planet_anomaly", &[]),
		(8, "mining_location", &["PlanetaryMiningLocation_Name"]),
		(20, "alexandrite", &[]),
		(21, "benitoite", &[]),
		(22, "bromellite", &[]),
		(23, "grandidierite", &[]),
		(24, "low_temperature_diamond", &[]),
		(25, "monazite", &[]),
		(26, "musgravite", &[]),
		(27, "painite", &[]),
		(28, "platinum", &[]),
		(29, "rhodplumsite", &[]),
		(30, "serendibite", &[]),
		(31, "tritium", &[]),
		(32, "void_opal", &["opal"]),
		(33, "bauxite", &[]),
		(34, "bertrandite", &[]),
		(35, "cobalt", &[]),
		(36, "coltan", &[]),
		(37, "gallite", &[]),
		(38, "hydrogen_peroxide", &[]),
		(39, "indite", &[]),
		(40, "lepidolite", &[]),
		(41, "liquid_oxygen", &[]),
		(42, "lithium_hydroxide", &[]),
		(43, "methane_clathrate", &[]),
		(44, "methanol_monohydrate_crystals", &[]),
		(45, "praseodymium", &[]),
		(46, "rutile", &[]),
		(47, "samarium", &[]),
		(48, "uraninite", &[]),
		(49, "water", &[]),
		(101, "aleoida", &["Codex_Ent_Aleoids_Genus_Name"]),
		(102, "amphora_plant", &["Codex_Ent_Vents_Name"]),
		(103, "anemone", &["Codex_Ent_Sphere_Name"]),
		(104, "bacterium", &["Codex_Ent_Bacterial_Genus_Name"]),
		(105, "bark_mounds", &["Codex_Ent_Cone_Name"]),
		(106, "brain_trees", &["Codex_Ent_Brancae_Name"]),
		(107, "cactoida", &["Codex_Ent_Cactoid_Genus_Name"]),
		(108, "clypeus", &["Codex_Ent_Clypeus_Genus_Name"]),
		(109, "concha", &["Codex_Ent_Conchas_Genus_Name"]),
		(
			110,
			"crystalline_shards",
			&["Codex_Ent_Ground_Struct_Ice_Name"],
		),
		(111, "electricae", &["Codex_Ent_Electricae_Genus_Name"]),
		(112, "fonticulua", &["Codex_Ent_Fonticulus_Genus_Name"]),
		(113, "frutexa", &["Codex_Ent_Shrubs_Genus_Name"]),
		(114, "fumerola", &["Codex_Ent_Fumerolas_Genus_Name"]),
		(115, "fungoida", &["Codex_Ent_Fungoids_Genus_Name"]),
		(116, "osseus", &["Codex_Ent_Osseus_Genus_Name"]),
		(117, "radicoida", &["Codex_Ent_Ingensradices_Genus_Name"]),
		(118, "recepta", &["Codex_Ent_Recepta_Genus_Name"]),
		(119, "sinuous_tubers", &["Codex_Ent_Tube_Name"]),
		(120, "stratum", &["Codex_Ent_Stratum_Genus_Name"]),
		(121, "tubus", &["Codex_Ent_Tubus_Genus_Name"]),
		(122, "tussock", &["Codex_Ent_Tussocks_Genus_Name"]),
	])
});

/// What kind of place a station is.
pub static STATION_TYPE: Vocabulary = Vocabulary::new("station_type", &["station"], || {
	list(&[
		(1, "coriolis", &["Coriolis Starport"]),
		(2, "orbis", &["Orbis Starport", "ONeilOrbis"]),
		(
			3,
			"ocellus",
			&["Ocellus Starport", "Bernal", "BernalSphere"],
		),
		(4, "dodec", &["Dodec Starport"]),
		(5, "asteroid_base", &["asteroid"]),
		(6, "outpost", &[]),
		(7, "mega_ship", &[]),
		(8, "fleet_carrier", &["Drake-Class Carrier"]),
		(9, "squadron_carrier", &[]),
		(10, "planetary_port", &["CraterPort"]),
		(
			11,
			"planetary_outpost",
			&["CraterOutpost", "SurfaceStation"],
		),
		(12, "settlement", &["OnFootSettlement"]),
		(13, "surface_settlement", &[]),
		(14, "dockable_planet_station", &[]),
		(15, "space_construction_depot", &[]),
		(16, "planetary_construction_depot", &[]),
	])
});

/// What a station offers.
pub static STATION_SERVICE: Vocabulary = Vocabulary::new("station_service", &[], || {
	list(&[
		(1, "apex_interstellar", &[]),
		(2, "autodock", &[]),
		(3, "bartender", &["bar"]),
		(4, "black_market", &[]),
		(
			5,
			"cartographics",
			&["exploration", "universal_cartographics"],
		),
		(
			6,
			"carrier_administration",
			&["fleet_carrier_administration"],
		),
		(7, "carrier_fuel", &["fleet_carrier_fuel"]),
		(8, "carrier_management", &["fleet_carrier_management"]),
		(9, "carrier_vendor", &["fleet_carrier_vendor"]),
		(
			10,
			"construction",
			&["construction_services", "colonisation_contribution"],
		),
		(11, "contacts", &[]),
		(12, "crew_lounge", &[]),
		(13, "dock", &["docking"]),
		(14, "engineering", &["engineer", "workshop"]),
		(15, "flight_controller", &["flight_control"]),
		(16, "frontline_solutions", &[]),
		(
			17,
			"interstellar_factors",
			&["facilitator", "interstellar_factors_contact"],
		),
		(18, "livery", &[]),
		(19, "market", &["commodities"]),
		(20, "material_trader", &[]),
		(21, "missions", &["mission_board"]),
		(22, "missions_generated", &[]),
		(23, "module_packs", &[]),
		(24, "on_dock_mission", &[]),
		(25, "outfitting", &[]),
		(26, "pioneer_supplies", &[]),
		(27, "powerplay", &[]),
		(28, "redemption_office", &["voucher_redemption"]),
		(29, "refinery", &["refinery_contact"]),
		(30, "refuel", &[]),
		(31, "repair", &[]),
		(32, "restock", &["rearm"]),
		(33, "search_and_rescue", &["search_rescue"]),
		(34, "shipyard", &[]),
		(35, "shop", &[]),
		(36, "social_space", &[]),
		(37, "squadron_bank", &[]),
		(38, "station_menu", &[]),
		(39, "station_operations", &[]),
		(
			40,
			"system_colonization",
			&["system_colonisation", "registering_colonisation"],
		),
		(41, "technology_broker", &["tech_broker"]),
		(42, "tuning", &[]),
		(43, "underworld_contact", &[]),
		(44, "vista_genomics", &[]),
	])
});

/// An unusual condition of a station.
pub static STATION_STATE: Vocabulary = Vocabulary::new("station_state", &[], || {
	list(&[
		(1, "construction", &[]),
		(2, "damaged", &[]),
		(3, "damaged_human", &[]),
		(4, "under_attack", &[]),
		(5, "under_repairs", &[]),
		(6, "abandoned", &[]),
	])
});

/// Who may dock at a carrier.
pub static DOCKING_ACCESS: Vocabulary = Vocabulary::new("docking_access", &[], || {
	list(&[
		(0, "none", &[]),
		(1, "all", &[]),
		(2, "friends", &[]),
		(3, "squadron", &[]),
		(4, "squadron_friends", &[]),
	])
});

/// What a minor faction is going through.
pub static FACTION_STATE: Vocabulary = Vocabulary::new("faction_state", &["factionstate"], || {
	list(&[
		(0, "none", &[]),
		(1, "blight", &[]),
		(2, "boom", &[]),
		(3, "bust", &[]),
		(4, "civil_liberty", &[]),
		(5, "civil_unrest", &[]),
		(6, "civil_war", &[]),
		(7, "cold_war", &[]),
		(8, "drought", &[]),
		(9, "election", &[]),
		(10, "expansion", &[]),
		(11, "famine", &[]),
		(12, "historic_event", &[]),
		(13, "infrastructure_failure", &[]),
		(14, "investment", &[]),
		(15, "lockdown", &[]),
		(16, "natural_disaster", &[]),
		(17, "outbreak", &[]),
		(18, "pirate_attack", &[]),
		(19, "public_holiday", &[]),
		(20, "retreat", &[]),
		(21, "revolution", &[]),
		(22, "technological_leap", &[]),
		(23, "terrorist_attack", &["terrorism"]),
		(24, "trade_war", &[]),
		(25, "war", &[]),
	])
});

/// How content the people of a faction are. A lower code is happier.
pub static HAPPINESS: Vocabulary = Vocabulary::new("happiness", &["factionhappinessband"], || {
	list(&[
		(1, "elated", &["1"]),
		(2, "happy", &["2"]),
		(3, "discontented", &["3"]),
		(4, "unhappy", &["4"]),
		(5, "despondent", &["5"]),
	])
});

/// A galactic power.
pub static POWER: Vocabulary = Vocabulary::new("power", &[], || {
	list(&[
		(1, "aisling_duval", &[]),
		(2, "archon_delaine", &[]),
		(3, "arissa_lavigny_duval", &["A. Lavigny-Duval"]),
		(4, "denton_patreus", &[]),
		(5, "edmund_mahon", &[]),
		(6, "felicia_winters", &[]),
		(7, "jerome_archer", &[]),
		(8, "li_yong_rui", &[]),
		(9, "nakato_kaine", &[]),
		(10, "pranav_antal", &[]),
		(11, "yuri_grom", &[]),
		(12, "zemina_torval", &[]),
		(13, "zachary_hudson", &[]),
	])
});

/// How firmly a power holds a system.
pub static POWER_STATE: Vocabulary = Vocabulary::new("power_state", &[], || {
	list(&[
		(0, "unoccupied", &[]),
		(1, "exploited", &[]),
		(2, "fortified", &[]),
		(3, "stronghold", &[]),
		(4, "contested", &[]),
	])
});

/// How two factions settle who controls an asset.
pub static CONFLICT_TYPE: Vocabulary = Vocabulary::new("conflict_type", &[], || {
	list(&[(1, "war", &[]), (2, "civil_war", &[]), (3, "election", &[])])
});

/// How far a conflict has come.
pub static CONFLICT_STATUS: Vocabulary = Vocabulary::new("conflict_status", &[], || {
	list(&[
		(0, "concluded", &[]),
		(1, "pending", &[]),
		(2, "active", &[]),
	])
});

/// Gases and mixtures that name an atmosphere, with other spellings. Its place
/// in the list, from 1, is the part of the code from 8 up.
const ATMOSPHERES: &[&[&str]] = &[
	&["ammonia"],
	&["ammonia_rich"],
	&["ammonia_and_oxygen", "ammonia_oxygen"],
	&["argon"],
	&["argon_rich"],
	&["carbon_dioxide"],
	&["carbon_dioxide_rich"],
	&["helium"],
	&["metallic_vapor", "metallic_vapour"],
	&["methane"],
	&["methane_rich"],
	&["neon"],
	&["neon_rich"],
	&["nitrogen"],
	&["oxygen"],
	&["silicate_vapor", "silicate_vapour"],
	&["sulfur_dioxide", "sulphur_dioxide"],
	&["water"],
	&["water_rich"],
	&["earth_like", "suitable_for_water_based_life"],
];

/// The atmosphere of a planet: the gas that names it, and whether it is hot, thin or thick.
/// [`Vocabulary::name_of`] gives it as one name.
// The code is `8 * gas`, plus 4 if it is hot, plus 1 if it is thin or 2 if it is thick.
pub static ATMOSPHERE: Vocabulary = Vocabulary::new("atmosphere", &[], || {
	let mut terms = vec![Term {
		code: 0,
		name: "none".into(),
		aliases: vec!["no atmosphere".into(), "thick no atmosphere".into()],
	}];
	for (gas, spellings) in (1..).zip(ATMOSPHERES) {
		for (heat, hot) in [(0, ""), (4, "hot_")] {
			for (density, thickness) in [(0, ""), (1, "thin_"), (2, "thick_")] {
				let mut names = spellings
					.iter()
					.map(|gas| format!("{hot}{thickness}{gas}"))
					.collect::<Vec<_>>();
				names.extend(
					names
						.clone()
						.iter()
						.map(|name| format!("{name}_atmosphere")),
				);
				terms.push(Term {
					code: 8 * gas + heat + density,
					name: names.remove(0).into(),
					aliases: names.into_iter().map(Into::into).collect(),
				});
			}
		}
	}
	terms
});

/// What volcanoes erupt, with other spellings. Its place in the list, from 1, is
/// the part of the code from 8 up.
const ERUPTIONS: &[&[&str]] = &[
	&["water"],
	&["carbon_dioxide"],
	&["ammonia"],
	&["methane"],
	&["nitrogen"],
	&["silicate_vapor", "silicate_vapour"],
	&["metallic"],
	&["rocky"],
];

/// The volcanism of a planet: what erupts, whether from geysers or as magma, and whether
/// it is minor or major. [`Vocabulary::name_of`] gives it as one name.
// The code is `8 * substance`, plus 4 for geysers instead of magma, plus 1 if it is minor
// or 2 if it is major.
pub static VOLCANISM: Vocabulary = Vocabulary::new("volcanism", &[], || {
	let mut terms = vec![Term {
		code: 0,
		name: "none".into(),
		aliases: vec!["no volcanism".into()],
	}];
	for (substance, spellings) in (1..).zip(ERUPTIONS) {
		for (form, kind) in [(0, "magma"), (4, "geysers")] {
			for (strength, amount) in [(0, ""), (1, "minor_"), (2, "major_")] {
				let mut names = spellings
					.iter()
					.map(|substance| format!("{amount}{substance}_{kind}"))
					.collect::<Vec<_>>();
				names.extend(names.clone().iter().map(|name| format!("{name}_volcanism")));
				terms.push(Term {
					code: 8 * substance + form + strength,
					name: names.remove(0).into(),
					aliases: names.into_iter().map(Into::into).collect(),
				});
			}
		}
	}
	terms
});

/// What stations trade. A term's name is the game's symbol. [`crate::catalog`]
/// has the rest.
pub static COMMODITY: Vocabulary = Vocabulary::new("commodity", &[], || {
	catalog::terms(&catalog::COMMODITIES, |item| (item.symbol, item.name))
});

/// Ship parts that stations sell, by the game's symbol.
pub static MODULE: Vocabulary = Vocabulary::new("module", &[], || {
	catalog::terms(&catalog::MODULES, |item| (item.symbol, None))
});

/// Ships that stations sell, by the game's symbol.
pub static SHIP: Vocabulary = Vocabulary::new("ship", &[], || {
	catalog::terms(&catalog::SHIPS, |item| (item.symbol, item.name))
});

/// What commanders on foot collect, by the game's symbol.
pub static ONFOOT_MATERIAL: Vocabulary = Vocabulary::new("onfoot_material", &[], || {
	catalog::terms(&catalog::ONFOOT_MATERIALS, |item| (item.symbol, item.name))
});

/// Columns whose code is their place among the names.
fn columns(names: &[&'static str]) -> Vec<Term> {
	names
		.iter()
		.zip(0..)
		.map(|(&name, code)| Term {
			code,
			name: name.into(),
			aliases: vec![name.replace("sulfur", "sulphur").into()],
		})
		.collect()
}

/// Finds a gas among [`GASES`]. Not stored as codes.
pub(crate) static GAS: Vocabulary = Vocabulary::new("gas", &[], || columns(&GASES));

/// Finds a material among [`MATERIALS`]. Not stored as codes.
pub(crate) static MATERIAL: Vocabulary = Vocabulary::new("material", &[], || columns(&MATERIALS));

/// Signal sources in space that stay for days or longer.
pub static SYSTEM_SIGNAL: Vocabulary = Vocabulary::new("system_signal", &[], || {
	list(&[
		(1, "resource_site", &["MULTIPLAYER_SCENARIO14_TITLE"]),
		(2, "resource_site_low", &["MULTIPLAYER_SCENARIO77_TITLE"]),
		(3, "resource_site_high", &["MULTIPLAYER_SCENARIO78_TITLE"]),
		(
			4,
			"resource_site_hazardous",
			&["MULTIPLAYER_SCENARIO79_TITLE"],
		),
		(5, "nav_beacon", &["MULTIPLAYER_SCENARIO42_TITLE"]),
		(
			6,
			"compromised_nav_beacon",
			&["MULTIPLAYER_SCENARIO80_TITLE"],
		),
		(7, "tourist_beacon", &[]),
		(8, "conflict_zone_low", &["Warzone_PointRace_Low"]),
		(9, "conflict_zone_medium", &["Warzone_PointRace_Med"]),
		(10, "conflict_zone_high", &["Warzone_PointRace_High"]),
		(11, "thargoid_conflict_zone_low", &["Warzone_TG_Low"]),
		(12, "thargoid_conflict_zone_medium", &["Warzone_TG_Med"]),
		(13, "thargoid_conflict_zone_high", &["Warzone_TG_High"]),
		(
			14,
			"thargoid_conflict_zone_very_high",
			&["Warzone_TG_VeryHigh"],
		),
		(15, "power_conflict_zone_low", &["Warzone_Powerplay_Low"]),
		(16, "power_conflict_zone_medium", &["Warzone_Powerplay_Med"]),
		(17, "power_conflict_zone_high", &["Warzone_Powerplay_High"]),
		(18, "titan", &[]),
		(19, "installation", &[]),
		(20, "mega_ship", &[]),
		(
			21,
			"colonization_beacon",
			&[
				"EXT_PANEL_ColonisationBeacon_Site",
				"EXT_PANEL_ColonisationBeacon_DeploymentSite",
			],
		),
		(22, "checkpoint", &["FIXED_EVENT_CHECKPOINT"]),
		(23, "capital_ship", &["FIXED_EVENT_CAPSHIP"]),
		(24, "convoy", &["FIXED_EVENT_CONVOY"]),
		(25, "debris", &["FIXED_EVENT_DEBRIS"]),
		(26, "high_threat_5", &["FIXED_EVENT_HIGHTHREATSCENARIO_T5"]),
		(27, "high_threat_6", &["FIXED_EVENT_HIGHTHREATSCENARIO_T6"]),
		(28, "high_threat_7", &["FIXED_EVENT_HIGHTHREATSCENARIO_T7"]),
		(29, "scenario_81", &["MULTIPLAYER_SCENARIO81_TITLE"]),
		(30, "number_station", &["FIXED_EVENT_NUMBERSTATION"]),
		(31, "listening_post", &[]),
		(32, "life_cloud", &["Fixed_Event_Life_Cloud"]),
		(33, "life_ring", &["Fixed_Event_Life_Ring"]),
		(34, "ring_hotspot", &["SAA_RingHotspot"]),
		(35, "other", &[]),
		(
			36,
			"distribution_center",
			&["FIXED_EVENT_DISTRIBUTIONCENTRE"],
		),
		(37, "probe", &["FIXED_EVENT_PROBE"]),
		(
			38,
			"conflict_aftermath",
			&["Aftermath_Large", "Aftermath_Medium", "Aftermath_Small"],
		),
		(
			39,
			"operation_counter_attack",
			&["Operations_CounterAttack_Megaship_name"],
		),
		(
			40,
			"operation_extreme_conflict",
			&["Operations_ExtremeCZ_BodySite_Name"],
		),
		(
			41,
			"operation_reclaim",
			&["Operations_Megaship_Massacre_Megaship_Reclaim_name"],
		),
		(
			42,
			"operation_strike",
			&["Operations_Megaship_Massacre_Megaship_Strike_name"],
		),
		(
			43,
			"operation_data_recovery",
			&["Operations_PriorityDataRecovery_Megaship_Name"],
		),
		(44, "operation_runner", &["Operations_Runner_Name"]),
	])
});

/// The regions into which the codex divides the galaxy. The game numbers them.
pub static CODEX_REGION: Vocabulary = Vocabulary::new("codex_region", &["codexregionname"], || {
	list(&[
		(1, "galactic_centre", &["1"]),
		(2, "empyrean_straits", &["2"]),
		(3, "rykers_hope", &["3"]),
		(4, "odins_hold", &["4"]),
		(5, "norma_arm", &["5"]),
		(6, "arcadian_stream", &["6"]),
		(7, "izanami", &["7"]),
		(8, "inner_orion_perseus_conflux", &["8"]),
		(9, "inner_scutum_centaurus_arm", &["9"]),
		(10, "norma_expanse", &["10"]),
		(11, "trojan_belt", &["11"]),
		(12, "the_veils", &["12"]),
		(13, "newtons_vault", &["13"]),
		(14, "the_conduit", &["14"]),
		(15, "outer_orion_perseus_conflux", &["15"]),
		(16, "orion_cygnus_arm", &["16"]),
		(17, "temple", &["17"]),
		(18, "inner_orion_spur", &["18"]),
		(19, "hawkings_gap", &["19"]),
		(20, "drymans_point", &["20"]),
		(21, "sagittarius_carina_arm", &["21"]),
		(22, "mare_somnia", &["22"]),
		(23, "acheron", &["23"]),
		(24, "formorian_frontier", &["24"]),
		(25, "hieronymus_delta", &["25"]),
		(26, "outer_scutum_centaurus_arm", &["26"]),
		(27, "outer_arm", &["27"]),
		(28, "aquilas_halo", &["28"]),
		(29, "errant_marches", &["29"]),
		(30, "perseus_arm", &["30"]),
		(31, "formidine_rift", &["31"]),
		(32, "vulcan_gate", &["32"]),
		(33, "elysian_shore", &["33"]),
		(34, "sanguineous_rim", &["34"]),
		(35, "outer_orion_spur", &["35"]),
		(36, "achilless_altar", &["36"]),
		(37, "xibalba", &["37"]),
		(38, "lyras_song", &["38"]),
		(39, "tenebrae", &["39"]),
		(40, "the_abyss", &["40"]),
		(41, "keplers_crest", &["41"]),
		(42, "the_void", &["42"]),
	])
});
