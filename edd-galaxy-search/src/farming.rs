//! How to farm a raw material: documented farms, and catalog bodies ranked by
//! how the material is collected there rather than by its share of the surface.
//!
//! Nothing here measures drops. Composition says which materials a body has, not
//! how many nodes a site holds or how many drops an hour gives.
use crate::body::Signal;
use serde::Serialize;
use serde_json::{Value, json};

/// Where a claim about collecting materials comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Source {
	/// The title of the page.
	pub title: &'static str,
	/// The address of the page on the web.
	pub url: &'static str,
	/// The date the source shows, `YYYY-MM-DD`.
	pub published: &'static str,
	/// The game version the source names, if any.
	pub game_version: Option<&'static str>,
}

/// How to estimate the share of a material among everything that drops at one kind of
/// site.
///
/// It is a historical model from players, not a measured probability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Pool {
	/// What to shoot or collect there, for example "Crystalline Fragments".
	pub name: &'static str,
	/// The kind of site that has it.
	pub found_at: &'static str,
	/// The materials that can drop, by the names that searches use.
	pub members: &'static [&'static str],
	/// How the share is calculated, as a sentence for people.
	pub rule: &'static str,
	/// Where the model comes from.
	pub sources: &'static [Source],
	/// What to keep in mind, as sentences for people.
	pub caveats: &'static [&'static str],
}

const SELENIUM_GEOLOGY: Pool = Pool {
	name: "Crystalline Fragments",
	found_at: "geological sites",
	members: &[
		"arsenic",
		"chromium",
		"germanium",
		"manganese",
		"selenium",
		"vanadium",
		"zinc",
		"zirconium",
	],
	rule: "The historical Selenium Finder estimate divides selenium abundance by the combined abundance of the reported pool members.",
	sources: &[Source {
		title: "Selenium Finder method and pool",
		url: "https://www.reddit.com/r/EliteMiners/comments/gkye2i",
		published: "2020-05-16",
		game_version: None,
	}],
	caveats: &[
		"EDTools marks this method obsolete in Odyssey. Geological signals do not locate individual nodes.",
		"Missing competitors can inflate the estimated share. Check the dated brain-tree reports separately.",
	],
};

/// The way to collect a material that the catalog can rank, if one is known.
#[must_use]
pub(crate) fn pool_of(material: &str) -> Option<&'static Pool> {
	(material == "selenium").then_some(&SELENIUM_GEOLOGY)
}

/// A place where a player reported collecting a material.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Farm {
	/// The raw material, by the name that searches use, for example `selenium`.
	pub material: &'static str,
	/// The name of the system.
	pub system: &'static str,
	/// The name of the body.
	pub body: &'static str,
	/// Latitude and longitude in degrees, where the report starts.
	pub coordinates: Option<[f64; 2]>,
	/// A landmark visible from orbit.
	pub landmark: Option<&'static str>,
	/// Which way to go from the start, as a sentence for people.
	pub headings: Option<&'static str>,
	/// What to shoot or pick up.
	pub method: &'static str,
	/// Other materials that the report says drop there.
	pub also_drops: &'static [&'static str],
	/// What the report says one visit gave, in its own words.
	pub reported_yield: Option<&'static str>,
	/// Where the report was published.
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
		reported_yield: Some("Up to 180 selenium and 237 technetium"),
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
pub(crate) fn farms_of(material: &str) -> impl Iterator<Item = &'static Farm> {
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
		let count = Signal::of(row)
			.into_iter()
			.find(|signal| signal.name() == "geological" && signal.ring.is_none())
			.and_then(|signal| signal.count);
		match count {
			Some(count) if count > 0 => (Self::Reported, Some(count)),
			_ if !row["signals_at"].is_null() => (Self::NoneReported, count),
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

/// Rank in every map shell before its LIMIT. The two-point gaps keep the
/// geology evidence tiers separate even at a share of 100%. Signal code 2 is
/// geological in `BODY_SIGNAL`. Only fixed column names from the pool enter SQL.
pub(crate) fn selenium_rank() -> String {
	let others = SELENIUM_GEOLOGY
		.members
		.iter()
		.filter(|&&name| name != "selenium")
		.map(|name| format!("greatest(b.material_{name}_pct::float8, 0)"))
		.collect::<Vec<_>>()
		.join(" + ");
	format!(
		"(CASE WHEN EXISTS (SELECT 1 FROM galaxy.body_signal g
		WHERE g.system_address = b.system_address AND g.body_id = b.body_id
		AND g.ring = 0 AND g.signal = 2 AND g.count > 0) THEN 4
		WHEN b.signals_at IS NULL THEN 2 ELSE 0 END
		+ coalesce(b.material_selenium_pct::float8 /
			(b.material_selenium_pct::float8 + nullif({others}, 0)), 0))"
	)
}

/// Report only measured competitors. Without a second observation a sparse
/// composition could look like a perfect site, so leave its share unknown.
fn competitors(row: &Value, material: &str, pool: &Pool) -> Vec<(&'static str, f64)> {
	let mut others: Vec<_> = pool
		.members
		.iter()
		.copied()
		.filter(|name| *name != material)
		.filter_map(|name| Some((name, percent(row, name).filter(|value| *value > 0.0)?)))
		.collect();
	others.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
	others
}

pub(crate) fn assess(row: &Value, material: &str, pool: Option<&Pool>) -> Value {
	let (geology, sites) = Geology::of(row);
	let surface = percent(row, material);
	let mut reasons = vec![match geology {
		Geology::Reported => format!("{} geological signals reported.", sites.unwrap_or_default()),
		Geology::NoneReported => "The signal scan lists no geological signals.".to_owned(),
		Geology::Unknown => "No surface signal scan is available.".to_owned(),
	}];
	let mut pool_share = None;
	let mut competing = None;
	if let Some(pool) = pool {
		let others = competitors(row, material, pool);
		if let Some(value) = surface.filter(|value| *value > 0.0 && !others.is_empty()) {
			let total = value + others.iter().map(|other| other.1).sum::<f64>();
			let share = 100.0 * value / total;
			let names = others
				.iter()
				.map(|other| other.0)
				.collect::<Vec<_>>()
				.join(", ");
			reasons.push(format!(
				"Historical estimate of {share:.1}% of the reported {} pool, shared with {names}.",
				pool.name,
			));
			pool_share = Some(share);
			competing = Some(
				others
					.iter()
					.map(|(name, percent)| json!({"name": name, "surface_percent": percent}))
					.collect::<Vec<_>>(),
			);
		} else {
			reasons.push("Too little composition data to estimate the pool share.".to_owned());
		}
	} else {
		reasons.push("No collection method is documented for this material.".to_owned());
	}
	reasons.push(match surface {
		Some(value) => format!("{value:.1}% of the surface, which does not set the drop rate."),
		None => "Its share of the surface is not reported.".to_owned(),
	});
	json!({
		"method": pool.filter(|_| geology == Geology::Reported)
			.map(|pool| json!({"collect": pool.name, "at": pool.found_at})),
		"evidence": "catalog_candidate",
		"geological_sites": geology.name(),
		"geological_signals": sites,
		"surface_percent": surface,
		"pool_share_percent": pool_share,
		"competing_materials": competing,
		"reasons": reasons,
	})
}

pub(crate) fn ranking(pool: Option<&Pool>, by_distance: bool) -> &'static str {
	if by_distance {
		"Nearest first."
	} else if pool.is_some() {
		"Reported geology first, then unknown geology, then scans with none reported. Within each group, larger historical pool shares come first, unknown shares last. Distance breaks ties."
	} else {
		"Largest reported surface share first, then nearest. Surface share does not predict drops."
	}
}

#[cfg(test)]
mod tests {
	use super::*;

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

	#[test]
	fn fewer_competitors_beat_more_selenium() {
		let rich = body(
			"Rich",
			5.0,
			&json!({"selenium": 4.0, "zinc": 6.0, "chromium": 4.0, "germanium": 2.0, "iron": 20.0}),
			Some(2),
		);
		let lean = body(
			"Lean",
			9.0,
			&json!({"selenium": 1.5, "zinc": 1.5, "iron": 25.0}),
			Some(2),
		);
		let assessed = assess(&lean, "selenium", pool_of("selenium"));
		assert_eq!(assessed["pool_share_percent"].as_f64(), Some(50.0));
		assert_eq!(
			assessed["competing_materials"],
			json!([{"name": "zinc", "surface_percent": 1.5}])
		);
		let assessed = assess(&rich, "selenium", pool_of("selenium"));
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
		let assessed = assess(&mixed, "selenium", pool_of("selenium"));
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
	fn missing_geology_does_not_claim_a_method() {
		for count in [None, Some(0)] {
			let row = body("Unknown", 2.0, &json!({"selenium": 3.0}), count);
			let facts = assess(&row, "selenium", pool_of("selenium"));
			assert!(facts["method"].is_null());
			assert!(facts["pool_share_percent"].is_null());
			assert_eq!(facts["geological_signals"], json!(count));
		}
	}

	#[test]
	fn weighted_share_uses_the_reported_pool_only() {
		let row = body(
			"Row",
			1.0,
			&json!({"selenium": 3.0, "zinc": 1.0, "iron": 12.0}),
			Some(1),
		);
		let assessed = assess(&row, "selenium", pool_of("selenium"));
		assert_eq!(assessed["pool_share_percent"], 75.0);
		assert_eq!(assessed["method"]["collect"], "Crystalline Fragments");
		assert!(assess(&row, "iron", pool_of("iron"))["pool_share_percent"].is_null());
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
