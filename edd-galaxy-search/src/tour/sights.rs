//! Places along a way that are worth a look: rare stars, living worlds, rings, close
//! pairs and life, as far as the public reports have them.
use super::pace::Seconds;
use super::spots::{Task, TaskBody, number, string};
use crate::{
	near::{CELL, number as cell_number, run},
	terms::name_of,
};
use anyhow::Result;
use edd_galaxy_model::{
	report::FIRST_BELT,
	vocabulary::{BODY_CLASS, BODY_SIGNAL},
};
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgConnection, Postgres, QueryBuilder, Row};
use std::time::Duration;

/// How far from the way to look, in light-years. What is rare is worth a longer way.
const STARS: f64 = 50.0;
const WORLDS: f64 = 60.0;
const DETAILS: f64 = 24.0;
/// Every Earth-like world is worth more than this in credits, and few others are. There is
/// an index for it, so they are found without reading the others.
const RICH: i32 = 1_000_000;
/// So many of each at most. The nearest to the way come first.
const MOST_STARS: i64 = 15;
const MOST_WORLDS: i64 = 20;
/// Systems whose bodies are looked at one by one.
const MOST_SYSTEMS: i64 = 60;
/// Two planets are close if their centers are at most so many radii of the larger one
/// apart. Of ten pairs, one is.
const CLOSE: f64 = 6.0;
/// Rings are wide if they reach out so many times as far as their planet. One in ten does.
const WIDE: f64 = 6.0;
/// So many biological signals are worth a mention.
const LIVELY: u32 = 3;
const KM_PER_AU: f64 = 149_597_870.7;

/// Why a place is worth a look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sight {
	/// A black hole, supermassive ones too.
	BlackHole,
	/// A Wolf-Rayet star.
	WolfRayet,
	/// A neutron star.
	NeutronStar,
	/// A white dwarf.
	WhiteDwarf,
	/// An Earth-like world.
	EarthLike,
	/// An ammonia world.
	AmmoniaWorld,
	/// A water world.
	WaterWorld,
	/// Two planets whose centers are at most six radii of the larger one apart.
	ClosePair,
	/// A planet with rings above ground that a ship can land on.
	RingedGround,
	/// Rings that reach out at least six times as far as their planet.
	WideRings,
	/// A body with at least three biological signals.
	Life,
}

impl Sight {
	/// The kind of a star or world that is a sight by itself.
	fn of_class(class: &str) -> Option<Self> {
		Some(match class {
			"black_hole" | "supermassive_black_hole" => Self::BlackHole,
			"W" | "WN" | "WNC" | "WC" | "WO" => Self::WolfRayet,
			"neutron_star" => Self::NeutronStar,
			"earth_like" => Self::EarthLike,
			"ammonia_world" => Self::AmmoniaWorld,
			"water_world" => Self::WaterWorld,
			// The other classes that begin with this letter have no capital after it.
			_ if class.starts_with('D') => Self::WhiteDwarf,
			_ => return None,
		})
	}

	const fn is_star(self) -> bool {
		matches!(
			self,
			Self::BlackHole | Self::WolfRayet | Self::NeutronStar | Self::WhiteDwarf
		)
	}

	const fn is_world(self) -> bool {
		matches!(
			self,
			Self::EarthLike | Self::AmmoniaWorld | Self::WaterWorld
		)
	}

	/// What it counts for beside the others. Rare ones count for more.
	const fn worth(self) -> f64 {
		match self {
			Self::BlackHole => 12.0,
			Self::WolfRayet | Self::EarthLike => 9.0,
			Self::NeutronStar => 8.0,
			Self::WhiteDwarf => 7.0,
			Self::AmmoniaWorld | Self::ClosePair | Self::RingedGround => 6.0,
			Self::WideRings => 4.0,
			Self::WaterWorld | Self::Life => 3.0,
		}
	}
}

/// The worth of a place, with a little more for each signal of life beyond the first few.
pub(super) fn worth(sight: Sight, biological: Option<u32>) -> f64 {
	let more = biological.unwrap_or(0).saturating_sub(LIVELY).min(4);
	sight.worth() + f64::from(more)
}

/// A part of the way.
#[derive(Clone, Copy, Debug)]
pub(super) struct Section {
	pub from: [f64; 3],
	pub to: [f64; 3],
}

impl Section {
	/// The nearest point of the way, as a share of its length.
	fn share(&self, at: [f64; 3]) -> f64 {
		let (mut along, mut length) = (0.0, 0.0);
		for ((at, from), to) in at.into_iter().zip(self.from).zip(self.to) {
			along += (at - from) * (to - from);
			length += (to - from).powi(2);
		}
		if length > 0.0 {
			(along / length).clamp(0.0, 1.0)
		} else {
			0.0
		}
	}

	/// In which of so many parts of it a place is.
	pub(super) fn part(&self, at: [f64; 3], parts: usize) -> usize {
		#[expect(
			clippy::cast_possible_truncation,
			clippy::cast_precision_loss,
			clippy::cast_sign_loss,
			reason = "a few parts"
		)]
		let part = (self.share(at) * parts as f64) as usize;
		part.min(parts - 1)
	}

	fn point(&self, share: f64) -> [f64; 3] {
		[0, 1, 2].map(|axis| self.from[axis] + share * (self.to[axis] - self.from[axis]))
	}

	/// How far a place is from the way.
	fn distance(&self, at: [f64; 3]) -> f64 {
		super::distance(at, self.point(self.share(at)))
	}

	/// The map cells that have anything so near to the way, and some more.
	fn cells(&self, radius: f64) -> Vec<i32> {
		let half = CELL / 2.0;
		let range = |axis: usize| {
			let (from, to) = (self.from[axis], self.to[axis]);
			let first = ((from.min(to) - radius) / CELL).floor();
			let last = ((from.max(to) + radius) / CELL).floor();
			std::iter::successors(Some(first), |at| Some(at + 1.0))
				.take_while(move |at| *at <= last)
		};
		let mut cells = Vec::new();
		for x in range(0) {
			for y in range(1) {
				for z in range(2) {
					let middle = [x, y, z].map(|at| at * CELL + half);
					if self.distance(middle) <= radius + half * 3_f64.sqrt() {
						cells.push(cell_number(x, y, z));
					}
				}
			}
		}
		cells.sort_unstable();
		cells.dedup();
		cells
	}

	/// SQL for the cells of a table with `x`, `y` and `z`.
	fn push_cells(&self, query: &mut QueryBuilder<Postgres>, table: &str, radius: f64) {
		query.push(format!(
			"galaxy.cell({table}.x, {table}.y, {table}.z) = ANY("
		));
		query.push_bind(self.cells(radius)).push(")");
	}

	/// SQL for how far a row of such a table is from the way.
	fn push_distance(&self, query: &mut QueryBuilder<Postgres>, table: &str) {
		let axes = ["x", "y", "z"];
		let length = super::distance(self.from, self.to).powi(2).max(1e-9);
		query.push("(SELECT sqrt(");
		for (axis, name) in axes.into_iter().enumerate() {
			query.push(if axis == 0 { "" } else { " + " });
			query.push(format!("({table}.{name} - "));
			query
				.push_bind(self.from[axis])
				.push("::float8 - t.share * ");
			query
				.push_bind(self.to[axis] - self.from[axis])
				.push("::float8) ^ 2");
		}
		query.push(") FROM (SELECT greatest(0, least(1, (");
		for (axis, name) in axes.into_iter().enumerate() {
			query.push(if axis == 0 { "" } else { " + " });
			query.push(format!("({table}.{name} - "));
			query.push_bind(self.from[axis]).push("::float8) * ");
			query
				.push_bind(self.to[axis] - self.from[axis])
				.push("::float8");
		}
		query.push(") / ").push_bind(length);
		query.push("::float8)) AS share) AS t)");
	}
}

/// What to look for. Each takes one statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
	Stars,
	Worlds,
	Details,
}

pub(super) const KINDS: [Kind; 3] = [Kind::Stars, Kind::Worlds, Kind::Details];

/// SQL for the row of a body `b` in the system `f`.
fn body_row(more: &str) -> String {
	format!(
		"jsonb_build_object('system', jsonb_build_object('address', f.address::text,
				'name', galaxy.system_name(f.address, f.region, f.name),
				'position_ly', jsonb_build_array(f.x, f.y, f.z)),
			'body_id', b.body_id,
			'name', {},
			'class', {},
			'arrival_ls', b.arrival_ls,
			'gravity_g', b.gravity_g,
			'landable', b.landable,
			'scanned_at', b.scanned_at,
			'value_cr', (SELECT v.value_cr FROM galaxy.body_value AS v
				WHERE v.system_address = b.system_address AND v.body_id = b.body_id),
			'biological', (SELECT g.count FROM galaxy.body_signal AS g WHERE g.system_address = b.system_address
				AND g.body_id = b.body_id AND g.ring = 0 AND g.signal = {}){more})",
		body_name("b"),
		name_of(&BODY_CLASS, "b.class"),
		biological(),
	)
}

/// SQL for the name of a body in the system `f`.
fn body_name(b: &str) -> String {
	format!(
		"coalesce({b}.name, CASE WHEN {b}.designation IS NOT NULL THEN btrim(concat(
			galaxy.system_name(f.address, f.region, f.name), ' ', {b}.designation)) END)"
	)
}

fn biological() -> i16 {
	BODY_SIGNAL.code("biological").unwrap_or_default()
}

/// The codes of the classes that are such a sight.
fn classes(is_it: impl Fn(Sight) -> bool) -> Vec<i16> {
	let terms = BODY_CLASS.terms().iter();
	terms
		.filter(|term| Sight::of_class(&term.name).is_some_and(&is_it))
		.map(|term| term.code)
		.collect()
}

fn statement(kind: Kind, section: &Section, widest: f64, max_ls: f32) -> QueryBuilder<Postgres> {
	let mut query = QueryBuilder::new("SELECT ");
	match kind {
		Kind::Stars => {
			query.push(format!(
				"jsonb_build_object('system', jsonb_build_object('address', f.address::text,
						'name', galaxy.system_name(f.address, f.region, f.name),
						'position_ly', jsonb_build_array(f.x, f.y, f.z)),
					'class', {}, 'arrival_ls', 0, 'scanned_at', f.updated_at) AS row
				FROM (SELECT s.*, ",
				name_of(&BODY_CLASS, "f.star_class")
			));
			section.push_distance(&mut query, "s");
			query.push(" AS distance FROM galaxy.system AS s WHERE ");
			section.push_cells(&mut query, "s", widest.min(STARS));
			query.push(" AND s.star_class = ANY(");
			query.push_bind(classes(Sight::is_star));
			query.push(") OFFSET 0) AS f WHERE f.distance <= ");
			query.push_bind(widest.min(STARS));
			// White dwarfs are the most common of them.
			query.push(" ORDER BY f.star_class = ANY(");
			query.push_bind(classes(|sight| sight == Sight::WhiteDwarf));
			query.push("), f.distance, f.address LIMIT ");
			query.push_bind(MOST_STARS);
		}
		Kind::Worlds => {
			query.push(body_row(""));
			query.push(" AS row FROM (SELECT v.*, ");
			section.push_distance(&mut query, "v");
			query.push(" AS distance FROM galaxy.body_value AS v WHERE ");
			section.push_cells(&mut query, "v", widest.min(WORLDS));
			query.push(" AND v.value_cr >= ").push_bind(RICH);
			query.push(" OFFSET 0) AS v JOIN galaxy.body AS b USING (system_address, body_id) ");
			query.push(
				"JOIN galaxy.system AS f ON f.address = v.system_address WHERE b.class = ANY(",
			);
			query.push_bind(classes(Sight::is_world));
			query.push(") AND b.arrival_ls <= ").push_bind(max_ls);
			query
				.push(" AND v.distance <= ")
				.push_bind(widest.min(WORLDS));
			// Water worlds are the most common of them.
			query.push(" ORDER BY b.class = ANY(");
			query.push_bind(classes(|sight| sight == Sight::WaterWorld));
			query.push("), v.distance, v.system_address, v.body_id LIMIT ");
			query.push_bind(MOST_WORLDS);
		}
		Kind::Details => {
			query.push(body_row(&format!(
				", 'ring_radii', ring.radii, 'companion', {}, 'companion_km', pair.km",
				body_name("pair")
			)));
			query.push(" AS row FROM (SELECT * FROM (SELECT s.*, ");
			section.push_distance(&mut query, "s");
			query.push(" AS distance FROM galaxy.system AS s WHERE s.body_count > 0 AND ");
			section.push_cells(&mut query, "s", widest.min(DETAILS));
			query.push(" OFFSET 0) AS s WHERE s.distance <= ");
			query.push_bind(widest.min(DETAILS));
			query.push(" ORDER BY s.distance, s.address LIMIT ");
			query.push_bind(MOST_SYSTEMS);
			query.push(
				") AS f JOIN galaxy.body AS b ON b.system_address = f.address
				LEFT JOIN LATERAL (SELECT max(r.outer_radius_km) / nullif(b.radius_km, 0) AS radii FROM galaxy.ring AS r
					WHERE r.system_address = b.system_address AND r.body_id = b.body_id AND r.ordinal < ",
			);
			query.push_bind(FIRST_BELT);
			// Two bodies on opposite sides of the point that both go around.
			query.push(format!(
				") AS ring ON b.kind = 3
				LEFT JOIN LATERAL (SELECT c.name, c.designation,
						(b.semi_major_axis_au + c.semi_major_axis_au)::float8 * {KM_PER_AU} AS km
					FROM galaxy.body AS c JOIN galaxy.body AS p ON p.system_address = c.system_address AND p.body_id = c.parent_id
					WHERE c.system_address = b.system_address AND c.parent_id = b.parent_id AND c.body_id <> b.body_id
						AND c.kind = 3 AND p.kind = 1 AND (c.radius_km, c.body_id) < (b.radius_km, b.body_id)
					LIMIT 1) AS pair ON b.kind = 3 AND pair.km <= b.radius_km * {CLOSE}
				WHERE b.arrival_ls <= "
			));
			query.push_bind(max_ls);
			query.push(" AND (b.kind = 2 AND b.class = ANY(");
			query.push_bind(classes(Sight::is_star));
			query.push(") OR b.kind = 3 AND (b.class = ANY(");
			query.push_bind(classes(Sight::is_world));
			query.push(format!(
				") OR pair.km IS NOT NULL OR ring.radii >= {WIDE} OR b.landable AND ring.radii > 0
					OR EXISTS (SELECT FROM galaxy.body_signal AS g WHERE g.system_address = b.system_address AND g.body_id = b.body_id
						AND g.ring = 0 AND g.signal = {} AND g.count >= {LIVELY})))
				ORDER BY f.distance, f.address, b.body_id",
				biological()
			));
		}
	}
	query
}

/// The rows of one kind, or nothing if there is not enough time.
pub(super) async fn find(
	db: &mut PgConnection,
	kind: Kind,
	section: &Section,
	widest: f64,
	max_ls: f32,
	time: Duration,
) -> Result<Option<Vec<Value>>> {
	let rows = run(db, statement(kind, section, widest, max_ls), time).await?;
	let rows = rows.map(|rows| rows.iter().map(|row| row.try_get("row")).collect());
	Ok(rows.transpose()?)
}

/// What a row is worth a look for, the best reason first. The other facts are with it.
pub(super) fn task(row: &Value) -> Option<Task> {
	let class = string(&row["class"]);
	let landable = row["landable"].as_bool();
	let biological = number(&row["biological"]);
	let ring_radii = row["ring_radii"].as_f64();
	let companion_km = row["companion_km"].as_f64();
	let sight = [
		class.as_deref().and_then(Sight::of_class),
		companion_km.map(|_| Sight::ClosePair),
		ring_radii.and_then(|radii| {
			let wide = (radii >= WIDE).then_some(Sight::WideRings);
			let ground = landable == Some(true) && radii > 0.0;
			ground.then_some(Sight::RingedGround).or(wide)
		}),
		biological
			.is_some_and(|count| count >= LIVELY)
			.then_some(Sight::Life),
	];
	let sight = sight.into_iter().flatten().reduce(|best, other| {
		if other.worth() > best.worth() {
			other
		} else {
			best
		}
	})?;
	Some(Task::See {
		sight,
		body: TaskBody {
			body_id: row["body_id"].as_i64(),
			body: string(&row["name"]),
			class,
			arrival_ls: row["arrival_ls"].as_f64(),
			gravity_g: row["gravity_g"].as_f64(),
			biological,
			reported_at: string(&row["scanned_at"]),
			seconds: Seconds::default(),
		},
		landable,
		ring_radii,
		companion: string(&row["companion"]),
		companion_km,
		credits: row["value_cr"].as_i64(),
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn every_class_of_a_sight_is_known_and_nothing_else_is_one() {
		let names = |is_it: fn(Sight) -> bool| -> Vec<_> {
			let codes = classes(is_it).into_iter();
			codes
				.map(|code| BODY_CLASS.name_of(code).unwrap())
				.collect()
		};
		assert_eq!(
			names(Sight::is_world),
			["earth_like", "water_world", "ammonia_world"]
		);
		let stars = names(Sight::is_star);
		assert_eq!(stars.len(), 23);
		assert!(stars.contains(&"DA") && stars.contains(&"WC") && !stars.contains(&"M"));
	}

	#[test]
	fn a_section_has_the_cells_around_it() {
		let section = Section {
			from: [0.0, 0.0, 0.0],
			to: [300.0, 0.0, 300.0],
		};
		assert!((section.distance([150.0, 30.0, 150.0]) - 30.0).abs() < 1e-9);
		assert!((section.distance([-30.0, 0.0, 0.0]) - 30.0).abs() < 1e-9);
		let cells = section.cells(40.0);
		for at in [[0.0; 3], [150.0, 39.0, 150.0], [328.0, 0.0, 300.0]] {
			assert!(cells.contains(&crate::near::cell_at(at)), "{at:?}");
		}
		assert!(!cells.contains(&crate::near::cell_at([300.0, 0.0, 0.0])));
		// A single place is a way without a length.
		let here = Section {
			to: [0.0; 3],
			..section
		};
		assert!((here.distance([3.0, 4.0, 0.0]) - 5.0).abs() < 1e-9);
		assert_eq!(here.cells(1.0).len(), 8);
	}

	#[test]
	fn the_best_reason_comes_first() {
		let sight = |row: Value| match task(&row) {
			Some(Task::See { sight, .. }) => Some(sight),
			_ => None,
		};
		assert_eq!(
			sight(json!({"class": "neutron_star"})),
			Some(Sight::NeutronStar)
		);
		assert_eq!(
			sight(json!({"class": "water_world", "ring_radii": 7.0, "biological": 2})),
			Some(Sight::WideRings)
		);
		assert_eq!(
			sight(json!({"class": "icy", "ring_radii": 2.0, "landable": true})),
			Some(Sight::RingedGround)
		);
		assert_eq!(
			sight(json!({"class": "rocky", "companion_km": 9000.0})),
			Some(Sight::ClosePair)
		);
		assert_eq!(
			sight(json!({"class": "rocky", "biological": 5})),
			Some(Sight::Life)
		);
		assert_eq!(
			sight(json!({"class": "icy", "ring_radii": 2.0, "biological": 2})),
			None
		);
		assert_eq!(worth(Sight::Life, Some(5)), 5.0);
	}
}
