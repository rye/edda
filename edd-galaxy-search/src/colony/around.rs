//! The inhabited systems around a candidate.
//!
//! They are read once for each part of the map and compared here. A statement that
//! looks for the neighbors of tens of thousands of systems takes much longer.
use super::Politics;
use crate::{
	near::{Shell, cell_at, run},
	system::{CONTACT, RANGE},
};
use anyhow::Result;
use sqlx::{PgConnection, Postgres, QueryBuilder, Row, postgres::PgRow};
use std::{
	collections::{HashMap, HashSet},
	time::{Duration, Instant},
};

/// How far a Stronghold reaches, and how far to look for a supply hub.
pub(crate) const FAR: f64 = 30.0;
/// How far a Fortified system reaches.
pub(crate) const FORTIFIED: f64 = 20.0;
/// Refinery, extraction and industrial.
const SUPPLIERS: [i16; 3] = [7, 3, 5];
/// Fewer people than this produce too little to build a colony from.
const MANY: i64 = 1_000_000;

struct Neighbor {
	address: i64,
	at: [f64; 3],
	is_hub: bool,
	faction: Option<i32>,
	power: Option<i16>,
	/// How far its power reaches from it to acquire systems.
	reach: f64,
	/// Whether a claim can start here as the search asks.
	is_departure: bool,
}

/// Another system with its distance in light-years.
pub(super) type Place = (f64, i64);

/// What is around one place.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Surroundings {
	/// The nearest inhabited system.
	pub nearest: Option<Place>,
	/// Inhabited systems from which a claim can be made.
	pub neighbors: u32,
	pub hub: Option<Place>,
	pub support: Option<Place>,
	/// Whether one of the neighbors is as the search asks.
	pub has_departure: bool,
}

/// All inhabited systems that were read so far.
pub(super) struct Inhabited {
	politics: Politics,
	loaded: HashSet<i32>,
	/// By cubes as wide as [`FAR`], so what is around a place is in 27 of them.
	cubes: HashMap<[i64; 3], Vec<Neighbor>>,
	/// Map cells in which a system can be close enough to one of them.
	reachable: HashSet<i32>,
}

#[expect(
	clippy::cast_possible_truncation,
	reason = "places in the galaxy are far below 2^63"
)]
pub(crate) fn cube(at: [f64; 3]) -> [i64; 3] {
	at.map(|at| (at / FAR).floor() as i64)
}

pub(crate) fn corners(offsets: [f64; 3]) -> impl Iterator<Item = [f64; 3]> {
	(0..27).map(move |n| [offsets[n / 9], offsets[n / 3 % 3], offsets[n % 3]])
}

fn nearer(place: &mut Option<Place>, distance: f64, address: i64) {
	if place.is_none_or(|(least, at)| (distance, address) < (least, at)) {
		*place = Some((distance, address));
	}
}

impl Inhabited {
	pub(super) fn new(politics: Politics) -> Self {
		Self {
			politics,
			loaded: HashSet::new(),
			cubes: HashMap::new(),
			reachable: HashSet::new(),
		}
	}

	/// Reads those around a shell that are not read yet. False if the time was up.
	pub(super) async fn load(
		&mut self,
		db: &mut PgConnection,
		shell: &Shell,
		time: Duration,
	) -> Result<bool> {
		let start = Instant::now();
		let mut cells = shell.cells_around(FAR);
		cells.retain(|cell| !self.loaded.contains(cell));
		if cells.is_empty() {
			return Ok(true);
		}
		let mut query = QueryBuilder::new(
			"SELECT address, x, y, z, controlling_faction, power, power_state, population \
			>= ",
		);
		query.push_bind(MANY);
		query.push(" AND ARRAY[economy, second_economy] && ");
		query.push_bind(SUPPLIERS.to_vec());
		query.push(
			" AS is_hub FROM galaxy.system WHERE population > 0 AND galaxy.cell(x, y, z) = ANY(",
		);
		query.push_bind(cells.clone()).push(")");
		let Some(rows) = run(db, query, time).await? else {
			return Ok(false);
		};
		let mut found: Vec<_> = rows
			.iter()
			.map(|row| self.neighbor(row))
			.collect::<Result<_, _>>()?;
		if self.politics.needs_station() {
			let departures: Vec<_> = found
				.iter()
				.filter(|one| one.is_departure)
				.map(|one| one.address)
				.collect();
			let statement = self.contacts(departures);
			let Some(rows) = run(db, statement, time.saturating_sub(start.elapsed())).await? else {
				return Ok(false);
			};
			let owned: HashSet<i64> = rows
				.iter()
				.map(|row| row.try_get(0))
				.collect::<Result<_, _>>()?;
			for one in &mut found {
				one.is_departure &= owned.contains(&one.address);
			}
		}
		self.loaded.extend(cells);
		for one in found {
			self.add(one);
		}
		Ok(true)
	}

	fn neighbor(&self, row: &PgRow) -> Result<Neighbor, sqlx::Error> {
		let at = |axis| row.try_get::<f32, _>(axis).map(f64::from);
		let mut one = Neighbor {
			address: row.try_get("address")?,
			at: [at("x")?, at("y")?, at("z")?],
			is_hub: row.try_get::<Option<bool>, _>("is_hub")?.unwrap_or(false),
			faction: row.try_get("controlling_faction")?,
			power: row.try_get("power")?,
			reach: match row.try_get::<Option<i16>, _>("power_state")? {
				Some(2) => FORTIFIED,
				Some(3) => FAR,
				_ => 0.0,
			},
			is_departure: true,
		};
		let Politics { faction, power, .. } = self.politics;
		one.is_departure = faction.is_none_or(|wanted| one.faction == Some(wanted))
			&& power.is_none_or(|wanted| one.power == Some(wanted));
		Ok(one)
	}

	/// Those of some systems that have a station with a colonization contact as the
	/// search asks.
	fn contacts(&self, systems: Vec<i64>) -> QueryBuilder<Postgres> {
		let mut query = QueryBuilder::new(
			"SELECT DISTINCT t.system_address FROM galaxy.station AS t \
			WHERE t.system_address = ANY(",
		);
		query.push_bind(systems).push(") AND ").push(CONTACT);
		self.politics.claim.push_owner(&mut query);
		query
	}

	fn add(&mut self, one: Neighbor) {
		let range = f64::from(RANGE);
		if one.is_departure {
			// Cells are wider than twice the range, so the corners are in all of them.
			self.reachable.extend(
				corners([-range, 0.0, range])
					.map(|by| cell_at(std::array::from_fn(|axis| one.at[axis] + by[axis]))),
			);
		}
		self.cubes.entry(cube(one.at)).or_default().push(one);
	}

	/// So many of them that every cell within a radius is in reach.
	#[cfg(test)]
	pub(super) fn everywhere(center: [f64; 3], radius: f64) -> Self {
		let mut all = Self::new(Politics::default());
		all.reachable
			.extend(Shell::new(center, 0.0, radius).cells());
		all
	}

	/// Whether some place in a cell can be close enough to one of them.
	pub(super) fn can_reach(&self, cell: i32) -> bool {
		self.reachable.contains(&cell)
	}

	pub(super) fn around(&self, at: [f64; 3]) -> Surroundings {
		let mut found = Surroundings::default();
		let cubes = corners([-FAR, 0.0, FAR]).filter_map(|by| {
			self.cubes
				.get(&cube(std::array::from_fn(|axis| at[axis] + by[axis])))
		});
		for one in cubes.flatten() {
			let squared: f64 = (0..3).map(|axis| (one.at[axis] - at[axis]).powi(2)).sum();
			if squared > FAR * FAR {
				continue;
			}
			let distance = squared.sqrt();
			nearer(&mut found.nearest, distance, one.address);
			if distance <= f64::from(RANGE) {
				found.neighbors += 1;
				found.has_departure |= one.is_departure;
			}
			if one.is_hub {
				nearer(&mut found.hub, distance, one.address);
			}
			let wanted = self.politics.support;
			if one.power.is_some()
				&& distance <= one.reach
				&& wanted.is_none_or(|wanted| one.power == Some(wanted))
			{
				nearer(&mut found.support, distance, one.address);
			}
		}
		found
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn neighbor(address: i64, x: f64) -> Neighbor {
		Neighbor {
			address,
			at: [x, 0.0, 0.0],
			is_hub: false,
			faction: None,
			power: Some(3),
			reach: 0.0,
			is_departure: true,
		}
	}

	#[test]
	fn a_place_sees_its_neighbors_hubs_and_powers() {
		let mut inhabited = Inhabited::new(Politics::default());
		inhabited.add(neighbor(1, 14.0));
		inhabited.add(Neighbor {
			is_departure: false,
			..neighbor(2, -15.0)
		});
		inhabited.add(Neighbor {
			is_hub: true,
			reach: FORTIFIED,
			..neighbor(3, 22.0)
		});
		inhabited.add(Neighbor {
			reach: FAR,
			power: Some(4),
			..neighbor(4, -29.0)
		});
		inhabited.add(neighbor(5, 31.0));
		assert_eq!(
			inhabited.around([0.0; 3]),
			Surroundings {
				nearest: Some((14.0, 1)),
				neighbors: 2,
				hub: Some((22.0, 3)),
				support: Some((29.0, 4)),
				has_departure: true,
			}
		);
		inhabited.politics.support = Some(3);
		assert_eq!(inhabited.around([0.0; 3]).support, None);
		assert_eq!(inhabited.around([2.5, 0.0, 0.0]).support, Some((19.5, 3)));
		assert!(!inhabited.around([-1.5, 0.0, 0.0]).has_departure);
		assert_eq!(inhabited.around([0.0, 500.0, 0.0]), Surroundings::default());
	}

	#[test]
	fn cells_out_of_reach_are_not_read() {
		let mut inhabited = Inhabited::new(Politics::default());
		inhabited.add(neighbor(1, 30.0));
		let has = |x: f64| inhabited.can_reach(cell_at([x, 0.0, 0.0]));
		assert!(has(16.0) && has(44.0));
		assert!(!has(-1.0) && !has(65.0));
	}
}
