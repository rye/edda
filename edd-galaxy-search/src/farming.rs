//! How to farm a raw material: documented farms, and catalog bodies ranked by
//! how the material is collected there rather than by its share of the surface.
//!
//! Nothing here measures drops. Composition says which materials a body has, not
//! how many nodes a site holds or how many drops an hour gives.
use serde::Serialize;
use serde_json::{Value, json};
use std::cmp::Ordering;

/// Where a claim about collecting materials comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Source {
	pub title: &'static str,
	pub url: &'static str,
	/// The date the source shows, `YYYY-MM-DD`.
	pub published: &'static str,
	/// The game version the source names, if any.
	pub game_version: Option<&'static str>,
}

/// How much a statement about a pool of drops can be trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Membership {
	/// The materials of the pool come from a source that was checked.
	Sourced,
	/// No source that could be checked lists the materials of the pool, so the
	/// share of the material cannot be estimated.
	Unverified,
}

/// A kind of node that drops one of several materials that a body has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Pool {
	/// For example Crystalline Fragments.
	pub name: &'static str,
	/// Where the nodes are, for example geological sites.
	pub found_at: &'static str,
	/// The materials of the pool, when a source lists them.
	pub members: Option<&'static [&'static str]>,
	pub membership: Membership,
	/// How a node chooses among the members, as the sources describe it.
	pub rule: &'static str,
	pub sources: &'static [Source],
	/// What the sources leave open, for example a later game version.
	pub caveats: &'static [&'static str],
}

const SRV_PROSPECTING_3_3: Source = Source {
	title: "SRV prospecting made fun (3.3)",
	url: "https://inara.cz/elite/cmdr-logbook-entry/109795/32684",
	published: "2018-12-20",
	game_version: Some("3.3"),
};
const EDTOOLS_SELENIUM: Source = Source {
	title: "EDTools: High Selenium Planets",
	url: "https://www.edtools.cc/selenium",
	published: "2025-08-23",
	game_version: None,
};

/// Selenium at geological sites. One 3.3 report says that crystalline fragments
/// drop from a pool of materials by geological grade, and picks among the
/// members on the surface without regard to their percentages. No source that
/// could be read lists the members, so the share stays unknown.
pub const SELENIUM_GEOLOGY: Pool = Pool {
	name: "Crystalline Fragments",
	found_at: "geological sites",
	members: None,
	membership: Membership::Unverified,
	rule: "One drop per node from the pool's materials that the body has, chosen without regard to their surface percentages (one player's report from game version 3.3).",
	sources: &[SRV_PROSPECTING_3_3, EDTOOLS_SELENIUM],
	caveats: &[
		"The materials that share the pool with selenium are not listed by any source that could be checked, so no share is estimated.",
		"EDTools calls its geological selenium tool obsolete in Odyssey and points to brain trees instead.",
	],
};

/// The way to collect a material that the catalog can rank, if one is known.
#[must_use]
pub fn pool_of(material: &str) -> Option<&'static Pool> {
	(material == "selenium").then_some(&SELENIUM_GEOLOGY)
}

/// A place where a player reported collecting a material.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Farm {
	pub material: &'static str,
	pub system: &'static str,
	pub body: &'static str,
	/// Latitude and longitude in degrees, where the report starts.
	pub coordinates: Option<[f64; 2]>,
	/// A landmark visible from orbit, and headings to follow from the start.
	pub landmark: Option<&'static str>,
	pub headings: Option<&'static str>,
	/// What to shoot or pick up.
	pub method: &'static str,
	/// Other materials that the report says drop there.
	pub also_drops: &'static [&'static str],
	/// What the report says one visit gave, in its own words.
	pub reported_yield: Option<&'static str>,
	pub source: Source,
}

const RAW_MATERIAL_COLLECTION: Source = Source {
	title: "Raw Material Collection: Fill G4 Raw Materials Fast in Small Areas Without Relogging",
	url: "https://inara.cz/elite/cmdr-logbook-entry/481139/86501/",
	published: "2025-04-18",
	game_version: None,
};

/// Farms that players reported, with their sources. Eddington has not checked
/// them in the game.
pub const FARMS: &[Farm] = &[
	Farm {
		material: "selenium",
		system: "Synuefe SE-V b49-4",
		body: "Synuefe SE-V b49-4 B 3 a",
		coordinates: Some([-51.48, 63.90]),
		landmark: Some("Snake Wizard"),
		headings: Some("280° → 255°"),
		method: "Brain tree patches (3)",
		also_drops: &[],
		reported_yield: Some("Up to 237 selenium"),
		source: RAW_MATERIAL_COLLECTION,
	},
	Farm {
		material: "selenium",
		system: "HR 3230",
		body: "HR 3230 3 a a",
		coordinates: Some([17.89, 173.34]),
		landmark: Some("Block Valley"),
		headings: Some("10° → 270° → 310°"),
		method: "Brain tree patches (4)",
		also_drops: &["technetium", "niobium", "tin"],
		reported_yield: Some("Up to 180 and 237 of selenium and technetium, as published"),
		source: RAW_MATERIAL_COLLECTION,
	},
	Farm {
		material: "selenium",
		system: "Synuefe AN-H D11-101",
		body: "Synuefe AN-H D11-101 AB 1",
		coordinates: Some([71.63, -33.85]),
		landmark: None,
		headings: None,
		method: "Brain tree patch",
		also_drops: &[],
		reported_yield: Some("The patch yielded only selenium (one visit)"),
		source: Source {
			title: "Synuefe AN-H D11-101 AB 1",
			url: "https://inara.cz/elite/logbook/81657/",
			published: "2024-05-17",
			game_version: None,
		},
	},
];

/// The documented farms of a material.
pub fn farms_of(material: &str) -> impl Iterator<Item = &'static Farm> {
	FARMS.iter().filter(move |farm| farm.material == material)
}

/// What the scans say about geological sites on a body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Geology {
	Reported,
	Unknown,
	NoneReported,
}

impl Geology {
	fn of(row: &Value) -> (Self, Option<i64>) {
		let count = row["signals"].as_array().and_then(|signals| {
			signals
				.iter()
				.find(|signal| signal["name"] == "geological" && signal["ring"].is_null())
				.and_then(|signal| signal["count"].as_i64())
		});
		match count {
			Some(count) if count > 0 => (Self::Reported, Some(count)),
			_ if !row["signals_at"].is_null() => (Self::NoneReported, Some(0)),
			_ => (Self::Unknown, None),
		}
	}

	fn name(self) -> &'static str {
		match self {
			Self::Reported => "reported",
			Self::Unknown => "unknown",
			Self::NoneReported => "none_reported",
		}
	}
}

fn percent(row: &Value, material: &str) -> Option<f64> {
	row["materials_percent"][material].as_f64()
}

/// The share of a material among the members of a pool that a body has, in
/// percent, and the other members it has, most first. `None` if the body has no
/// reported composition.
fn share(row: &Value, material: &str, members: &[&str]) -> Option<(f64, Vec<(String, f64)>)> {
	row["materials_percent"].as_object()?;
	let mut present: Vec<(String, f64)> = members
		.iter()
		.filter_map(|name| percent(row, name).map(|value| ((*name).to_owned(), value)))
		.filter(|(_, value)| *value > 0.0)
		.collect();
	let has = present.iter().any(|(name, _)| name == material);
	#[allow(clippy::cast_precision_loss)]
	let value = if has {
		100.0 / present.len() as f64
	} else {
		0.0
	};
	present.retain(|(name, _)| name != material);
	present.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
	Some((value, present))
}

/// Describes how a body would be farmed for a material, with the reasons for its
/// place in the ranking.
#[must_use]
pub fn assess(row: &Value, material: &str, pool: Option<&Pool>) -> Value {
	let (geology, sites) = Geology::of(row);
	let surface = percent(row, material);
	let mut reasons = Vec::new();
	reasons.push(match geology {
		Geology::Reported => format!("{} geological signals reported.", sites.unwrap_or_default()),
		Geology::NoneReported => "A signal scan reported no geological signals.".to_owned(),
		Geology::Unknown => "Nobody reported its surface signals.".to_owned(),
	});
	let estimate = pool.and_then(|pool| pool.members.map(|members| (pool, members)));
	let mut pool_share = None;
	let mut competing = None;
	if let Some((value, others)) = estimate.and_then(|(_, members)| share(row, material, members)) {
		let names: Vec<_> = others.iter().map(|(name, _)| name.as_str()).collect();
		reasons.push(format!(
			"About {value:.0}% of {} drops, shared with {}.",
			pool.map_or("pool", |pool| pool.name),
			if names.is_empty() {
				"no other material of the pool".to_owned()
			} else {
				names.join(", ")
			},
		));
		pool_share = Some(value);
		competing = Some(
			others
				.into_iter()
				.map(|(name, percent)| json!({"name": name, "surface_percent": percent}))
				.collect::<Vec<_>>(),
		);
	} else {
		reasons.push(match (pool, estimate) {
			(Some(pool), None) => format!(
				"The materials of {} are not verified, so the share is unknown.",
				pool.name
			),
			(Some(_), Some(_)) => "No reported composition, so the share is unknown.".to_owned(),
			(None, _) => "No collection method is documented for this material.".to_owned(),
		});
	}
	reasons.push(match surface {
		Some(value) => format!("{value:.1}% of the surface, which does not set the drop rate."),
		None => "Its share of the surface is not reported.".to_owned(),
	});
	json!({
		"method": pool.map(|pool| json!({"collect": pool.name, "at": pool.found_at})),
		"evidence": "catalog_candidate",
		"geological_sites": geology.name(),
		"geological_signals": sites,
		"surface_percent": surface,
		"pool_membership": pool.map(|pool| pool.membership),
		"pool_share_percent": pool_share,
		"competing_materials": competing,
		"reasons": reasons,
	})
}

/// The order of candidates: bodies with geological sites first, then the larger
/// share of the pool, then more of the material on the surface, then nearest.
/// Unknown values come after known ones.
#[must_use]
pub fn compare(a: &Value, b: &Value, material: &str) -> Ordering {
	// Known values first, then the larger one.
	let key = |value: Option<f64>| (value.is_none(), -value.unwrap_or_default());
	let rank = |row: &Value| {
		(
			Geology::of(row).0,
			key(row["farming"]["pool_share_percent"].as_f64()),
			key(percent(row, material)),
		)
	};
	let distance = |row: &Value| row["distance_ly"].as_f64().unwrap_or(f64::INFINITY);
	let ((ga, sa, va), (gb, sb, vb)) = (rank(a), rank(b));
	ga.cmp(&gb)
		.then(sa.0.cmp(&sb.0))
		.then(sa.1.total_cmp(&sb.1))
		.then(va.0.cmp(&vb.0))
		.then(va.1.total_cmp(&vb.1))
		.then_with(|| distance(a).total_cmp(&distance(b)))
}

/// Words for the order of the candidates.
#[must_use]
pub fn ranking(pool: Option<&Pool>, by_distance: bool) -> &'static str {
	if by_distance {
		"Nearest first."
	} else if pool.is_some_and(|pool| pool.members.is_some()) {
		"Bodies with reported geological signals first, then the largest share of the pool's drops, then the most of the material on the surface, then nearest."
	} else {
		"Bodies with reported geological signals first, then the most of the material on the surface, then nearest. The share of the pool's drops is unknown, so the surface share only orders the candidates; it does not predict drops."
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const FRAGMENTS: Pool = Pool {
		members: Some(&["selenium", "zinc", "chromium", "germanium"]),
		membership: Membership::Sourced,
		..SELENIUM_GEOLOGY
	};

	fn body(name: &str, distance: f64, materials: &Value, geological: Option<i64>) -> Value {
		let mut row = json!({
			"name": name,
			"distance_ly": distance,
			"materials_percent": materials,
			"signals": null,
			"signals_at": null,
		});
		if let Some(count) = geological {
			row["signals"] = json!([{"name": "geological", "count": count, "ring": null}]);
			row["signals_at"] = json!("2026-01-01T00:00:00Z");
		}
		row
	}

	fn ranked(mut rows: Vec<Value>, pool: Option<&Pool>) -> Vec<String> {
		for row in &mut rows {
			row["farming"] = assess(row, "selenium", pool);
		}
		rows.sort_by(|a, b| compare(a, b, "selenium"));
		rows.iter()
			.map(|row| row["name"].as_str().unwrap_or_default().to_owned())
			.collect()
	}

	#[test]
	fn fewer_competitors_beat_more_selenium() {
		let rich = body(
			"Rich",
			5.0,
			&json!({"selenium": 4.0, "zinc": 3.0, "chromium": 2.0, "germanium": 1.0, "iron": 20.0}),
			Some(2),
		);
		let lean = body(
			"Lean",
			9.0,
			&json!({"selenium": 1.5, "zinc": 4.0, "iron": 25.0}),
			Some(2),
		);
		assert_eq!(
			ranked(vec![rich.clone(), lean.clone()], Some(&FRAGMENTS)),
			["Lean", "Rich"]
		);
		let assessed = assess(&lean, "selenium", Some(&FRAGMENTS));
		assert_eq!(assessed["pool_share_percent"].as_f64(), Some(50.0));
		assert_eq!(
			assessed["competing_materials"],
			json!([{"name": "zinc", "surface_percent": 4.0}])
		);
		let assessed = assess(&rich, "selenium", Some(&FRAGMENTS));
		assert_eq!(assessed["pool_share_percent"].as_f64(), Some(25.0));
		assert_eq!(
			assessed["competing_materials"]
				.as_array()
				.map(|others| others
					.iter()
					.map(|other| other["name"].clone())
					.collect::<Vec<_>>()),
			Some(vec![json!("zinc"), json!("chromium"), json!("germanium")])
		);
	}

	#[test]
	fn mixed_geology_names_competitors_and_promises_nothing() {
		let mixed = body(
			"Mixed",
			3.0,
			&json!({"selenium": 2.0, "zinc": 2.0, "chromium": 2.0}),
			Some(4),
		);
		let assessed = assess(&mixed, "selenium", Some(&FRAGMENTS));
		assert_eq!(assessed["evidence"], "catalog_candidate");
		assert_eq!(
			assessed["competing_materials"].as_array().map(Vec::len),
			Some(2)
		);
		let reasons = assessed["reasons"].to_string();
		assert!(reasons.contains("does not set the drop rate"), "{reasons}");
		assert!(
			!reasons.contains("per hour") && !reasons.contains("guarantee"),
			"{reasons}"
		);
	}

	#[test]
	fn geological_sites_first_and_unknown_kept_visible() {
		let without = body("Without", 1.0, &json!({"selenium": 3.0}), Some(0));
		let unknown = body("Unknown", 2.0, &json!({"selenium": 3.0}), None);
		let with = body("With", 3.0, &json!({"selenium": 1.0, "zinc": 1.0}), Some(1));
		assert_eq!(
			ranked(vec![without, unknown.clone(), with], Some(&FRAGMENTS)),
			["With", "Unknown", "Without"]
		);
		let assessed = assess(&unknown, "selenium", Some(&FRAGMENTS));
		assert_eq!(assessed["geological_sites"], "unknown");
		assert!(assessed["geological_signals"].is_null());
	}

	#[test]
	fn unverified_pool_estimates_nothing() {
		let row = body("Row", 1.0, &json!({"selenium": 3.0, "zinc": 1.0}), Some(1));
		let assessed = assess(&row, "selenium", pool_of("selenium"));
		assert!(assessed["pool_share_percent"].is_null());
		assert!(assessed["competing_materials"].is_null());
		assert_eq!(assessed["pool_membership"], "unverified");
		assert_eq!(assessed["method"]["collect"], "Crystalline Fragments");
		let lean = body("Lean", 1.0, &json!({"selenium": 1.0}), Some(1));
		assert_eq!(
			ranked(vec![lean, row], pool_of("selenium")),
			["Row", "Lean"]
		);
	}

	#[test]
	fn farms_are_attributed() {
		let farms: Vec<_> = farms_of("selenium").collect();
		assert_eq!(farms.len(), 3);
		for farm in farms {
			assert!(farm.coordinates.is_some(), "{}", farm.body);
			assert!(farm.source.url.starts_with("https://"));
			assert_eq!(farm.source.published.len(), 10);
		}
		assert_eq!(farms_of("polonium").count(), 0);
	}
}
