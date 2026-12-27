//! The reports about powers and factions, as the [rules](super::rules) need them.
use super::rules::{Anchor, Conflict, Fighter, Powers, Presence, Society};
use crate::{
	Near,
	colony::around::{FAR, FORTIFIED, corners, cube},
	near::{Shell, run},
};
use anyhow::Result;
use chrono::{DateTime, Utc};
use sqlx::{PgConnection, QueryBuilder, Row, postgres::PgRow};
use std::{
	collections::{HashMap, HashSet},
	time::{Duration, Instant},
};

/// An inhabited system.
pub(super) struct System {
	pub address: i64,
	pub at: [f64; 3],
	/// From the start of the search.
	pub distance: f64,
	pub factions_at: Option<DateTime<Utc>>,
	pub controller: Option<i32>,
	pub powers: Powers,
}

/// SQL for a row that [`System::read`] reads, from the system `s`.
const SYSTEM: &str =
	"SELECT s.address, s.x, s.y, s.z, s.factions_at, s.controlling_faction, s.power_at,
	s.power, s.power_state, s.power_progress, s.power_reinforcement, s.power_undermining,
	c.contenders, c.progress
	FROM galaxy.system AS s LEFT JOIN LATERAL (
		SELECT array_agg(c.power) AS contenders, array_agg(c.progress) AS progress
		FROM galaxy.system_power AS c WHERE s.power IS NULL AND c.system_address = s.address
	) AS c ON true WHERE ";

fn distance(one: [f64; 3], other: [f64; 3]) -> f64 {
	(0..3)
		.map(|axis| (one[axis] - other[axis]).powi(2))
		.sum::<f64>()
		.sqrt()
}

impl System {
	fn read(row: &PgRow, center: [f64; 3]) -> Result<Self, sqlx::Error> {
		let at = |axis| row.try_get::<f32, _>(axis).map(f64::from);
		let at = [at("x")?, at("y")?, at("z")?];
		let contenders: Option<Vec<i16>> = row.try_get("contenders")?;
		let progress: Option<Vec<f32>> = row.try_get("progress")?;
		let progress = progress.unwrap_or_default().into_iter().map(f64::from);
		Ok(Self {
			address: row.try_get("address")?,
			at,
			distance: distance(at, center),
			factions_at: row.try_get("factions_at")?,
			controller: row.try_get("controlling_faction")?,
			powers: Powers {
				at: row.try_get("power_at")?,
				controller: row.try_get("power")?,
				state: row.try_get("power_state")?,
				progress: row
					.try_get::<Option<f32>, _>("power_progress")?
					.map(f64::from),
				reinforcement: row.try_get("power_reinforcement")?,
				undermining: row.try_get("power_undermining")?,
				contenders: contenders
					.unwrap_or_default()
					.into_iter()
					.zip(progress)
					.collect(),
			},
		})
	}
}

/// Systems of named factions that are looked up one by one. With more the cells around
/// the start are quicker.
const FEW: usize = 2_000;

/// The systems within the radius that any of these factions is in. Nothing if they are
/// in many, or if the time was up.
pub(super) async fn with_factions(
	db: &mut PgConnection,
	factions: &[i32],
	near: &Near,
	time: Duration,
) -> Result<Option<Vec<System>>> {
	let start = Instant::now();
	let mut query = QueryBuilder::new(
		"SELECT system_address FROM galaxy.system_faction WHERE faction_id = ANY(",
	);
	query.push_bind(factions.to_vec());
	query.push(format!(") LIMIT {}", FEW + 1));
	let Some(rows) = run(db, query, time).await? else {
		return Ok(None);
	};
	if rows.len() > FEW {
		return Ok(None);
	}
	let addresses = rows
		.iter()
		.map(|row| row.try_get("system_address"))
		.collect::<Result<Vec<i64>, _>>()?;
	let mut query = QueryBuilder::new(SYSTEM);
	query
		.push("s.address = ANY(")
		.push_bind(addresses)
		.push(") AND ");
	Shell::whole(near).bound(&mut query, "s");
	let Some(rows) = run(db, query, time.saturating_sub(start.elapsed())).await? else {
		return Ok(None);
	};
	let systems = rows.iter().map(|row| System::read(row, near.center));
	Ok(Some(systems.collect::<Result<_, _>>()?))
}

/// The inhabited systems in the cells of a shell that were not read yet, and of those
/// around it from which a supported power can reach into it. Nothing if the time was up.
pub(super) async fn around(
	db: &mut PgConnection,
	shell: &Shell,
	anchors: &mut Anchors,
	time: Duration,
) -> Result<Option<Vec<System>>> {
	let mut cells = shell.cells_around(if anchors.powers.is_empty() { 0.0 } else { FAR });
	cells.retain(|cell| !anchors.loaded.contains(cell));
	if cells.is_empty() {
		return Ok(Some(Vec::new()));
	}
	let mut query = QueryBuilder::new(SYSTEM);
	query.push("s.population > 0 AND galaxy.cell(s.x, s.y, s.z) = ANY(");
	query.push_bind(cells.clone()).push(")");
	let Some(rows) = run(db, query, time).await? else {
		return Ok(None);
	};
	anchors.loaded.extend(cells);
	let systems = rows
		.iter()
		.map(|row| System::read(row, shell.center))
		.collect::<Result<Vec<_>, _>>()?;
	for system in &systems {
		anchors.add(system);
	}
	Ok(Some(systems))
}

/// Systems from which the supported powers reach others.
pub(super) struct Anchors {
	powers: Vec<i16>,
	loaded: HashSet<i32>,
	cubes: HashMap<[i64; 3], Vec<([f64; 3], Anchor)>>,
}

impl Anchors {
	pub(super) fn new(powers: Vec<i16>) -> Self {
		Self {
			powers,
			loaded: HashSet::new(),
			cubes: HashMap::new(),
		}
	}

	fn add(&mut self, system: &System) {
		if let (Some(power), Some(state @ (2 | 3))) =
			(system.powers.controller, system.powers.state)
			&& self.powers.contains(&power)
		{
			let anchor = Anchor {
				power,
				state,
				address: system.address,
				distance: 0.0,
				at: system.powers.at,
			};
			let cube = self.cubes.entry(cube(system.at)).or_default();
			cube.push((system.at, anchor));
		}
	}

	/// The nearest one of each power that reaches a place: 20 light-years from a
	/// Fortified system and 30 from a Stronghold.
	pub(super) fn of(&self, at: [f64; 3]) -> Vec<Anchor> {
		let mut nearest: Vec<Anchor> = Vec::new();
		if self.cubes.is_empty() {
			return nearest;
		}
		let cubes = corners([-FAR, 0.0, FAR]).filter_map(|by| {
			self.cubes
				.get(&cube(std::array::from_fn(|axis| at[axis] + by[axis])))
		});
		for (from, anchor) in cubes.flatten() {
			let anchor = Anchor {
				distance: distance(*from, at),
				..*anchor
			};
			if anchor.distance > if anchor.state == 3 { FAR } else { FORTIFIED } {
				continue;
			}
			match nearest.iter_mut().find(|one| one.power == anchor.power) {
				Some(one) if one.distance <= anchor.distance => {}
				Some(one) => *one = anchor,
				None => nearest.push(anchor),
			}
		}
		nearest
	}
}

/// The factions of some systems and their conflicts, by address. If `named` has any, only
/// of the systems that one of these is in. Nothing if the time was up.
pub(super) async fn societies(
	db: &mut PgConnection,
	addresses: Vec<i64>,
	named: Option<&[i32]>,
	time: Duration,
) -> Result<Option<HashMap<i64, Society>>> {
	let mut found = HashMap::<i64, Society>::with_capacity(addresses.len());
	if addresses.is_empty() {
		return Ok(Some(found));
	}
	let start = Instant::now();
	let mut query = QueryBuilder::new(
		"SELECT p.system_address, p.faction_id, p.influence, p.state, p.active_states, p.pending_states,
			f.allegiance
		FROM galaxy.system_faction AS p JOIN galaxy.faction AS f ON f.id = p.faction_id
		WHERE p.system_address = ANY(",
	);
	if let Some(named) = named {
		query.push(
			"ARRAY(SELECT DISTINCT n.system_address FROM galaxy.system_faction AS n
				WHERE n.system_address = ANY(",
		);
		query.push_bind(addresses.clone());
		query.push(") AND n.faction_id = ANY(");
		query.push_bind(named.to_vec()).push(")))");
	} else {
		query.push_bind(addresses.clone()).push(")");
	}
	let Some(rows) = run(db, query, time).await? else {
		return Ok(None);
	};
	for row in &rows {
		let states = |name| {
			row.try_get::<Option<Vec<i16>>, _>(name)
				.map(Option::unwrap_or_default)
		};
		let mut active = states("active_states")?;
		// Some reports have only the state that counts most.
		active.extend(row.try_get::<Option<i16>, _>("state")?);
		let society = found.entry(row.try_get("system_address")?).or_default();
		society.present.push(Presence {
			faction: row.try_get("faction_id")?,
			allegiance: row.try_get("allegiance")?,
			influence: row.try_get::<Option<f32>, _>("influence")?.map(f64::from),
			active,
			pending: states("pending_states")?,
		});
	}
	let mut query = QueryBuilder::new(
		"SELECT system_address, first_faction, second_faction, first_days_won, second_days_won,
			kind, status, first_stake, second_stake
		FROM galaxy.system_conflict WHERE system_address = ANY(",
	);
	let addresses = if named.is_some() {
		found.keys().copied().collect()
	} else {
		addresses
	};
	query.push_bind(addresses).push(")");
	let Some(rows) = run(db, query, time.saturating_sub(start.elapsed())).await? else {
		return Ok(None);
	};
	for row in &rows {
		let society = found.entry(row.try_get("system_address")?).or_default();
		society.conflicts.push(Conflict {
			kind: row.try_get("kind")?,
			status: row.try_get("status")?,
			sides: [
				Fighter {
					faction: row.try_get("first_faction")?,
					days_won: row.try_get("first_days_won")?,
					stake: row.try_get("first_stake")?,
				},
				Fighter {
					faction: row.try_get("second_faction")?,
					days_won: row.try_get("second_days_won")?,
					stake: row.try_get("second_stake")?,
				},
			],
		});
	}
	Ok(Some(found))
}
