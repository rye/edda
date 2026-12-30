//! Keeping `galaxy.body_value`: the bodies that are worth a detour.
use crate::writer::LOCK;
use anyhow::Result;
use edd_exploration_scoring::body_value::{
	Body, BodyValueInput, FORMULA_REVISION, PlanetClass, estimate_body_value,
};
use edd_galaxy_model::vocabulary::BODY_CLASS;
use sqlx::{Connection, PgConnection};
use std::{fmt::Write, sync::LazyLock};

/// Only bodies that are worth more than this many credits are stored. The
/// comment on the table says it too.
const LEAST_CR: i32 = 300_000;
/// No planet has so many times the mass of Earth.
const HEAVIEST: f32 = 10_000.0;
/// Pages of `galaxy.body` that one step of [`fill_values`] reads.
const PAGES: i64 = 4096;

/// The class of a planet in the formula, by its code in [`BODY_CLASS`].
fn planet_class(code: i16) -> Option<PlanetClass> {
	Some(match code {
		101 => PlanetClass::MetalRich,
		102 => PlanetClass::HighMetalContent,
		106 => PlanetClass::EarthLike,
		107 => PlanetClass::Water,
		108 => PlanetClass::Ammonia,
		113 => PlanetClass::ClassIGasGiant,
		114 => PlanetClass::ClassIIGasGiant,
		103..=105 | 109..=112 | 115..=119 => PlanetClass::Other,
		_ => return None,
	})
}

/// Credits for scanning and mapping a planet, if it is worth storing.
fn value(class: i16, terraformable: bool, mass_earths: f32) -> Option<i32> {
	if mass_earths > HEAVIEST {
		return None;
	}
	let estimate = estimate_body_value(BodyValueInput {
		body: Body::Planet {
			class: planet_class(class)?,
			earth_masses: mass_earths.into(),
			terraformable,
		},
		// Nobody knows whether these are still true when somebody gets there.
		was_discovered: None,
		was_mapped: None,
	})?;
	let credits = i32::try_from(estimate.mapped_credits?).ok()?;
	(credits > LEAST_CR).then_some(credits)
}

/// SQL for whether a body `b` can be worth enough, which few can. It spares the
/// others the way to the formula.
static CANDIDATE: LazyLock<String> = LazyLock::new(|| {
	let mut kinds = String::new();
	for class in BODY_CLASS.terms().iter().map(|term| term.code) {
		for terraformable in [false, true] {
			if value(class, terraformable, HEAVIEST).is_some() {
				let comma = if kinds.is_empty() { "" } else { ", " };
				let _ = write!(kinds, "{comma}({class}, {terraformable})");
			}
		}
	}
	format!("(b.mass_earths <= {HEAVIEST} AND (b.class, {TERRAFORMABLE}) IN ({kinds}))")
});

/// Terraformable or terraformed.
const TERRAFORMABLE: &str = "coalesce(b.terraforming IN (1, 3), false)";

/// A body that is or was worth enough, as it is stored now: its system and ID,
/// class, whether it is terraformable, mass, value, and the place of the system.
type Found = (
	i64,
	i16,
	Option<i16>,
	bool,
	Option<f32>,
	Option<i32>,
	f32,
	f32,
	f32,
);

/// Finds such bodies. `bodies` is what follows `FROM` to get the rows `b` of
/// `galaxy.body`.
async fn find(db: &mut PgConnection, bodies: &str) -> Result<Vec<Found>> {
	// The inner query comes first, because few of the bodies need their system.
	Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
		"SELECT f.*, s.x, s.y, s.z
		FROM (
			SELECT b.system_address, b.body_id, b.class, {TERRAFORMABLE} AS terraformable,
				b.mass_earths, v.value_cr
			FROM {bodies} LEFT JOIN galaxy.body_value AS v
				ON v.system_address = b.system_address AND v.body_id = b.body_id
			WHERE {candidate} OR v.value_cr IS NOT NULL
			OFFSET 0
		) AS f JOIN galaxy.system AS s ON s.address = f.system_address",
		candidate = *CANDIDATE
	)))
	.fetch_all(db)
	.await?)
}

/// Stores the values that have changed, and removes those that are now too low.
async fn store(db: &mut PgConnection, found: Vec<Found>) -> Result<()> {
	let (mut addresses, mut ids, mut values) = (Vec::new(), Vec::new(), Vec::new());
	let (mut x, mut y, mut z) = (Vec::new(), Vec::new(), Vec::new());
	for (address, id, class, terraformable, mass, stored, at_x, at_y, at_z) in found {
		let value = class
			.zip(mass)
			.and_then(|(class, mass)| value(class, terraformable, mass));
		if value != stored {
			addresses.push(address);
			ids.push(id);
			values.push(value);
			x.push(at_x);
			y.push(at_y);
			z.push(at_z);
		}
	}
	if addresses.is_empty() {
		return Ok(());
	}
	sqlx::query(
		"WITH new AS MATERIALIZED (
			SELECT * FROM unnest($1::bigint[], $2::real[], $3::real[], $4::real[], $5::integer[], $6::smallint[])
				AS n (system_address, x, y, z, value_cr, body_id)
		), gone AS (
			DELETE FROM galaxy.body_value AS v USING new AS n
			WHERE v.system_address = n.system_address AND v.body_id = n.body_id AND n.value_cr IS NULL
		)
		INSERT INTO galaxy.body_value (system_address, x, y, z, value_cr, body_id)
		SELECT * FROM new WHERE value_cr IS NOT NULL
		ON CONFLICT (system_address, body_id) DO UPDATE SET
			x = excluded.x, y = excluded.y, z = excluded.z, value_cr = excluded.value_cr",
	)
	.bind(addresses)
	.bind(x)
	.bind(y)
	.bind(z)
	.bind(values)
	.bind(ids)
	.execute(db)
	.await?;
	Ok(())
}

/// Brings the values up to date with the systems and bodies that a merge has just
/// written.
pub(crate) async fn merge_values(db: &mut PgConnection) -> Result<()> {
	let found = find(
		db,
		"stage_body AS g JOIN galaxy.body AS b
			ON b.system_address = g.system_address AND b.body_id = g.body_id",
	)
	.await?;
	store(db, found).await?;
	sqlx::raw_sql(
		"UPDATE galaxy.body_value AS v SET x = s.x, y = s.y, z = s.z
		FROM stage_system AS g JOIN galaxy.system AS s ON s.address = g.address
		WHERE v.system_address = g.address AND (v.x, v.y, v.z) <> (s.x, s.y, s.z)",
	)
	.execute(db)
	.await?;
	Ok(())
}

/// Stores the estimated credits of the bodies that were stored before there were values,
/// or with another formula.
///
/// Merges store the values themselves, and [`finish_load`](crate::finish_load) calls this.
/// So it is needed only after an update of the program. It goes through the table in steps,
/// prints its progress to standard error, and goes on where it stopped.
///
/// # Errors
/// Returns an error if a statement fails. The steps before are done then.
pub async fn fill_values(db: &mut PgConnection) -> Result<()> {
	let task = format!("values {FORMULA_REVISION} above {LEAST_CR}");
	// What is added to the table from now on comes from merges, which store the
	// values themselves.
	let (first, end): (i64, i64) = sqlx::query_as(
		"SELECT coalesce((SELECT max(step) FROM galaxy.progress WHERE task = $1), 0),
			pg_relation_size('galaxy.body') / current_setting('block_size')::bigint",
	)
	.bind(&task)
	.fetch_one(&mut *db)
	.await?;
	let mut said = first;
	let mut from = first;
	while from < end {
		let to = end.min(from + PAGES);
		step(db, &task, from, to).await?;
		from = to;
		if from == end || from >= said + end / 100 {
			eprintln!("valued {from} of {end} pages");
			said = from;
		}
	}
	sqlx::raw_sql("ANALYZE galaxy.body_value")
		.execute(db)
		.await?;
	Ok(())
}

async fn step(db: &mut PgConnection, task: &str, from: i64, to: i64) -> Result<()> {
	// In the order of the disk. A row that a merge has moved to another page
	// since got its value from that merge.
	let bodies = format!(
		"(SELECT * FROM galaxy.body WHERE ctid >= '({from},0)' AND ctid < '({to},0)') AS b"
	);
	let mut tx = db.begin().await?;
	// The server must not read a whole table for the few rows of a step.
	sqlx::raw_sql(
		"SET LOCAL enable_seqscan = off; SET LOCAL enable_hashjoin = off;
		SET LOCAL enable_mergejoin = off; SET LOCAL jit = off",
	)
	.execute(&mut *tx)
	.await?;
	// Everything is read once before the lock, so that the pages are in memory and
	// merges don't wait for the disk.
	find(&mut tx, &bodies).await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(LOCK)
		.execute(&mut *tx)
		.await?;
	let found = find(&mut tx, &bodies).await?;
	store(&mut tx, found).await?;
	sqlx::query("INSERT INTO galaxy.progress (task, step) VALUES ($1, $2)")
		.bind(task)
		.bind(to)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	/// The two ways to name a class lead to the same value.
	#[test]
	fn classes_agree_with_the_names_of_a_dump() {
		for (name, class) in [
			("Metal-rich body", 101),
			("High metal content world", 102),
			("Rocky body", 103),
			("Rocky Ice world", 104),
			("Icy body", 105),
			("Earth-like world", 106),
			("Water world", 107),
			("Ammonia world", 108),
			("Water giant", 109),
			("Gas giant with water-based life", 111),
			("Class I gas giant", 113),
			("Class II gas giant", 114),
			("Class III gas giant", 115),
			("Class V gas giant", 117),
			("Helium-rich gas giant", 118),
		] {
			assert_eq!(BODY_CLASS.code(name), Some(class), "{name}");
			for (state, terraformable) in [("Not terraformable", false), ("Terraformable", true)] {
				let input = BodyValueInput::from_spansh(&json!({
					"type": "Planet", "subType": name, "earthMasses": 2.5, "terraformingState": state,
				}));
				let expected = input
					.and_then(estimate_body_value)
					.and_then(|estimate| estimate.mapped_credits)
					.filter(|&credits| credits > 300_000)
					.map(|credits| i32::try_from(credits).unwrap());
				assert_eq!(value(class, terraformable, 2.5), expected, "{name} {state}");
			}
		}
		for term in BODY_CLASS.terms() {
			assert_eq!(planet_class(term.code).is_some(), term.code > 100);
		}
	}

	#[test]
	fn only_bodies_worth_a_detour_have_a_value() {
		assert_eq!(value(107, true, 1.0), Some(1_229_057));
		assert!(value(107, false, 1.0) < value(107, true, 1.0));
		assert_eq!(value(103, false, 1.0), None);
		assert_eq!(value(107, true, f32::NAN), None);
		assert_eq!(value(5, false, 1.0), None, "a star");
		assert_eq!(value(107, true, 2.0 * HEAVIEST), None);
		assert!(CANDIDATE.contains("(101, false)") && CANDIDATE.contains("(103, true)"));
		assert!(!CANDIDATE.contains("(102, false)"), "{}", *CANDIDATE);
	}
}
