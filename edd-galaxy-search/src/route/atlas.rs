//! The part of the galaxy that a request for routes has read. Every map cell is read
//! once, also if several legs need it, and again only for more of its systems.
use super::graph::Star;
use crate::{
	measure,
	near::{CELL, MIN_SHELL_TIME, number, run},
};
use anyhow::{Result, ensure};
use edd_galaxy_model::address::SystemAddress;
use sqlx::{PgConnection, QueryBuilder, Row};
use std::{
	collections::{HashMap, HashSet, hash_map::Entry},
	ops::RangeInclusive,
	time::{Duration, Instant},
};

/// The most cells to hold at once.
pub(super) const MOST_CELLS: usize = 80_000;
/// How many cells the first statement reads, and any at most. A statement that runs out
/// of time gives nothing, so they only get bigger if they are quick.
const FIRST_BATCH: usize = 64;
const LEAST_BATCH: usize = 16;
const MOST_BATCH: usize = 2_048;
/// The part of the time that is left which one statement should take at most.
const SHARE_OF_STATEMENT: f64 = 0.1;
/// Half the diagonal of a cell.
const HALF_CELL: f64 = CELL * 0.866_025_5;

/// A map cell by its place in each direction, not by the number that it has in the
/// index, which far apart cells share.
pub(super) type Cell = [i32; 3];

/// What was read from a cell.
struct Content {
	stars: Vec<Star>,
	/// Whether it has more systems than those.
	is_crowded: bool,
}

pub(super) struct Atlas {
	/// About the most systems to hold at once.
	pub most_systems: usize,
	/// Whether cells that a corridor does not need may make room for those that it does.
	forgets: bool,
	cells: HashMap<Cell, Content>,
	/// How many systems are held.
	held: usize,
	/// How many systems were read, again for each time.
	pub read: usize,
	batch: usize,
}

/// How reading some cells ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Read {
	Done,
	OutOfTime,
	/// There are more systems or cells than can be held.
	TooMuch,
}

impl Atlas {
	pub(super) fn new(most_systems: usize, forgets: bool) -> Self {
		Self {
			most_systems,
			forgets,
			cells: HashMap::new(),
			held: 0,
			read: 0,
			batch: FIRST_BATCH,
		}
	}

	pub(super) fn stars(&self) -> impl Iterator<Item = Star> + '_ {
		self.cells
			.values()
			.flat_map(|content| content.stars.iter().copied())
	}

	/// The systems of some cells. A trip can hold many others.
	pub(super) fn stars_in(&self, cells: &[Cell]) -> impl Iterator<Item = Star> {
		let contents = cells.iter().filter_map(|cell| self.cells.get(cell));
		contents.flat_map(|content| content.stars.iter().copied())
	}

	/// How many of some cells have more systems than were read.
	pub(super) fn crowded(&self, cells: &[Cell]) -> usize {
		let contents = cells.iter().filter_map(|cell| self.cells.get(cell));
		contents.filter(|content| content.is_crowded).count()
	}

	/// How many systems to read of each cell to have clearly more of those that are
	/// crowded, or nothing if none is or there is no room.
	pub(super) fn deeper(&self, cells: &[Cell], depth: usize) -> Option<usize> {
		let crowded = self.crowded(cells);
		if crowded == 0 {
			return None;
		}
		let held = if self.forgets {
			let contents = cells.iter().filter_map(|cell| self.cells.get(cell));
			contents.map(|content| content.stars.len()).sum()
		} else {
			self.held
		};
		// What a crowded cell has now makes room.
		let most = depth + self.most_systems.saturating_sub(held) / crowded;
		let deeper = (4 * depth).min(most);
		(deeper >= depth + depth / 2).then_some(deeper)
	}

	/// Whether a cell has to be read to have up to `depth` of its systems.
	fn is_open(&self, cell: &Cell, depth: usize) -> bool {
		self.cells
			.get(cell)
			.is_none_or(|content| content.is_crowded && content.stars.len() < depth)
	}

	/// Drops all cells but some. Answers whether that made room.
	fn forget_others(&mut self, cells: &[Cell]) -> bool {
		if !self.forgets {
			return false;
		}
		let keep: HashSet<&Cell> = cells.iter().collect();
		let before = self.cells.len();
		self.cells.retain(|cell, _| keep.contains(cell));
		self.held = self.stars().count();
		self.cells.len() < before
	}

	/// Reads up to `depth` systems of each of some cells, in their order as far as it
	/// goes. An answer can do without what is `extra`, so that is left alone if it is
	/// likely to be too much.
	pub(super) async fn read(
		&mut self,
		db: &mut PgConnection,
		cells: &[Cell],
		depth: usize,
		extra: bool,
		end: Instant,
	) -> Result<Read> {
		let open = cells.iter().copied();
		let open: Vec<Cell> = open.filter(|cell| self.is_open(cell, depth)).collect();
		let is_new = |atlas: &Self, cell: &Cell| !atlas.cells.contains_key(cell);
		let new = open.iter().filter(|cell| is_new(self, cell)).count();
		if new < open.len() {
			// More systems of a cell take longer.
			self.batch = (self.batch / 4).max(LEAST_BATCH);
		}
		// As many as the cells so far had.
		let expected = self.held * new / self.cells.len().max(1);
		let is_full = self.cells.len() + new > MOST_CELLS;
		if is_full || self.held + expected > self.most_systems {
			self.forget_others(cells);
			if extra && self.held + expected > self.most_systems {
				return Ok(Read::TooMuch);
			}
		}
		let room = MOST_CELLS.saturating_sub(self.cells.len());
		let mut open = &open[..];
		let is_too_wide = new > room;
		if is_too_wide {
			let mut left = room;
			let fits = open.iter().position(|cell| {
				let is_new = is_new(self, cell);
				let is_last = is_new && left == 0;
				left -= usize::from(is_new && left > 0);
				is_last
			});
			open = &open[..fits.unwrap_or(open.len())];
		}
		while !open.is_empty() {
			let room = self.most_systems.saturating_sub(self.held);
			if room == 0 {
				if self.forget_others(cells) {
					continue;
				}
				return Ok(Read::TooMuch);
			}
			// So a statement cannot go far over the limit, however full the cells are.
			let batch = self.batch.min(room / depth).max(LEAST_BATCH);
			let (some, rest) = open.split_at(batch.min(open.len()));
			let left = end.saturating_duration_since(Instant::now());
			if left < MIN_SHELL_TIME {
				return Ok(Read::OutOfTime);
			}
			// Neighbors in the index one after the other.
			let mut some = some.to_vec();
			some.sort_unstable();
			measure::shell();
			let begin = Instant::now();
			let Some(rows) = run(db, statement(&some, depth), left).await? else {
				return Ok(Read::OutOfTime);
			};
			self.pace(some.len(), begin.elapsed(), left);
			let mut found: HashMap<Cell, Content> = HashMap::with_capacity(some.len());
			for row in rows {
				let place: i64 = row.try_get("place")?;
				let addresses: Vec<i64> = row.try_get("addresses")?;
				Self::validate_addresses(&addresses)?;
				let [x, y, z] = ["x", "y", "z"].map(|axis| row.try_get::<Vec<f32>, _>(axis));
				let (x, y, z) = (x?, y?, z?);
				let classes: Vec<i16> = row.try_get("classes")?;
				let cell = usize::try_from(place - 1)
					.ok()
					.and_then(|place| some.get(place));
				let Some(&cell) = cell else {
					continue;
				};
				let is_crowded = addresses.len() > depth;
				let stars = addresses
					.into_iter()
					.zip(classes)
					.zip(x.into_iter().zip(y).zip(z))
					.map(|((address, class), ((x, y), z))| Star {
						address,
						at: [x, y, z],
						class,
					})
					.filter(|star| cell_of(star) == cell)
					.take(depth)
					.collect();
				found.insert(cell, Content { stars, is_crowded });
			}
			for cell in some {
				let content = found.remove(&cell).unwrap_or(Content {
					stars: Vec::new(),
					is_crowded: false,
				});
				self.read += content.stars.len();
				self.held += content.stars.len();
				if let Some(before) = self.cells.insert(cell, content) {
					self.held -= before.stars.len();
				}
			}
			open = rest;
		}
		Ok(if is_too_wide {
			Read::TooMuch
		} else {
			Read::Done
		})
	}

	/// Verify row identities before placing raw SQL addresses in the route graph.
	fn validate_addresses(addresses: &[i64]) -> Result<()> {
		ensure!(
			addresses
				.iter()
				.all(|&address| SystemAddress::from_i64(address).is_some()),
			"invalid stored system address in route atlas"
		);
		Ok(())
	}

	/// Chooses how many cells the next statement reads.
	#[expect(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		clippy::cast_precision_loss,
		reason = "a batch is a small number"
	)]
	fn pace(&mut self, cells: usize, took: Duration, left: Duration) {
		let share = left.as_secs_f64() * SHARE_OF_STATEMENT / took.as_secs_f64().max(1e-6);
		let next = (cells as f64 * share) as usize;
		self.batch = next.min(4 * self.batch).clamp(LEAST_BATCH, MOST_BATCH);
	}
}

/// Reads the systems of each cell as one row, which is much smaller than a row for each.
fn statement(cells: &[Cell], depth: usize) -> QueryBuilder<sqlx::Postgres> {
	let numbers: Vec<i32> = cells
		.iter()
		.map(|&cell| {
			let [x, y, z] = cell.map(f64::from);
			number(x, y, z)
		})
		.collect();
	let mut query = QueryBuilder::new("SELECT c.place, f.* FROM unnest(");
	query.push_bind(numbers).push(
		"::integer[]) WITH ORDINALITY AS c (cell, place), LATERAL (
		SELECT array_agg(n.address) AS addresses, array_agg(n.x) AS x, array_agg(n.y) AS y,
			array_agg(n.z) AS z, array_agg(coalesce(n.star_class, 0::smallint)) AS classes
		FROM (SELECT s.address, s.x, s.y, s.z, s.star_class FROM galaxy.system AS s
			WHERE galaxy.cell(s.x, s.y, s.z) = c.cell LIMIT ",
	);
	query.push_bind(i64::try_from(depth + 1).unwrap_or(i64::MAX));
	query.push(") AS n) AS f WHERE f.addresses IS NOT NULL");
	query
}

#[expect(
	clippy::cast_possible_truncation,
	reason = "every place in the galaxy has a small cell number"
)]
fn cell_at(at: f64) -> i32 {
	(at / CELL).floor() as i32
}

pub(super) fn cell_of(star: &Star) -> Cell {
	star.at.map(|at| cell_at(f64::from(at)))
}

/// Cells above and below each other, a bit for each, the lowest first.
type Column = [u64; 4];
/// The numbers of the index begin again beyond that.
const HEIGHTS: RangeInclusive<i32> = -128..=127;

/// Cells without repeats. Corridors that lie over each other add to it quickly.
#[derive(Default)]
pub(super) struct Cells {
	columns: HashMap<[i32; 2], Column>,
	/// In the order of the corridors.
	pub list: Vec<Cell>,
}

impl Cells {
	/// Adds every cell that has a part in a corridor, or none if there would be more
	/// than `most` cells. Answers whether it did.
	pub(super) fn add(&mut self, corridor: &Corridor, most: usize) -> bool {
		let mut new: Vec<([i32; 2], Column)> = Vec::new();
		let mut count = self.list.len();
		let fits = corridor.columns(|x, z, heights| {
			let mut column = [0; 4];
			let known = self.columns.get(&[x, z]).copied().unwrap_or_default();
			for y in heights {
				let bit = usize::try_from(y - HEIGHTS.start()).unwrap_or_default();
				column[bit / 64] |= (1 << (bit % 64)) & !known[bit / 64];
			}
			let more: u32 = column.iter().map(|part: &u64| part.count_ones()).sum();
			if more > 0 {
				count += more as usize;
				new.push(([x, z], column));
			}
			count <= most
		});
		if !fits {
			return false;
		}
		for ([x, z], column) in new {
			for y in HEIGHTS {
				let bit = usize::try_from(y - HEIGHTS.start()).unwrap_or_default();
				if column[bit / 64] & (1 << (bit % 64)) != 0 {
					self.list.push([x, y, z]);
				}
			}
			match self.columns.entry([x, z]) {
				Entry::Occupied(mut known) => {
					for (known, new) in known.get_mut().iter_mut().zip(column) {
						*known |= new;
					}
				}
				Entry::Vacant(place) => {
					place.insert(column);
				}
			}
		}
		true
	}
}

/// The space within some light-years of the straight line between two places.
#[derive(Clone, Copy, Debug)]
pub(super) struct Corridor {
	pub from: [f64; 3],
	pub to: [f64; 3],
	pub radius: f64,
}

impl Corridor {
	/// How far a place is from the straight line.
	pub(super) fn distance(&self, at: [f64; 3]) -> f64 {
		let along: [f64; 3] = std::array::from_fn(|axis| self.to[axis] - self.from[axis]);
		let square: f64 = along.iter().map(|part| part * part).sum();
		let share = if square > 0.0 {
			let part = (0..3).map(|axis| (at[axis] - self.from[axis]) * along[axis]);
			(part.sum::<f64>() / square).clamp(0.0, 1.0)
		} else {
			0.0
		};
		(0..3)
			.map(|axis| (at[axis] - self.from[axis] - share * along[axis]).powi(2))
			.sum::<f64>()
			.sqrt()
	}

	/// Calls `look` with every column of cells that have a part in the corridor, and some
	/// that only come close, until it answers `false`. Answers whether it never did.
	fn columns(&self, mut look: impl FnMut(i32, i32, RangeInclusive<i32>) -> bool) -> bool {
		let reach = self.radius + HALF_CELL;
		// The middles that a cell can have along an axis, if it is near the part of the
		// line between two shares of its length.
		let near = |axis: usize, (first, last): (f64, f64)| {
			let at = |share: f64| self.from[axis] + share * (self.to[axis] - self.from[axis]);
			let (low, high) = (at(first).min(at(last)), at(first).max(at(last)));
			(cell_at(low - reach), cell_at(high + reach))
		};
		// The part of the line that is within reach of a middle along an axis.
		let part = |axis: usize, cell: i32, (first, last): (f64, f64)| {
			let along = self.to[axis] - self.from[axis];
			let off = middle(cell) - self.from[axis];
			if along.abs() < 1e-9 {
				return (first, last);
			}
			let (a, b) = ((off - reach) / along, (off + reach) / along);
			(first.max(a.min(b)), last.min(a.max(b)))
		};
		let (low, high) = near(0, (0.0, 1.0));
		for x in low..=high {
			let line = part(0, x, (0.0, 1.0));
			if line.0 > line.1 {
				continue;
			}
			let (low, high) = near(2, line);
			for z in low..=high {
				let line = part(2, z, line);
				if line.0 > line.1 {
					continue;
				}
				let (low, high) = near(1, line);
				let mut heights = low.max(*HEIGHTS.start())..=high.min(*HEIGHTS.end());
				let is_in = |y: &i32| self.distance([middle(x), middle(*y), middle(z)]) <= reach;
				// The corridor has no dents, so what is between two of its cells is in it.
				let Some(low) = heights.find(is_in) else {
					continue;
				};
				let high = heights.rfind(is_in).unwrap_or(low);
				if !look(x, z, low..=high) {
					return false;
				}
			}
		}
		true
	}
}

fn middle(cell: i32) -> f64 {
	(f64::from(cell) + 0.5) * CELL
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_corridor_has_every_cell_that_it_touches() {
		for (from, to) in [
			([0.0, 0.0, 0.0], [900.0, -300.0, 500.0]),
			([-10.0, 5.0, 40.0], [-10.0, 5.0, -700.0]),
			([1.0, 2.0, 3.0], [1.0, 2.0, 3.0]),
			([500.0, 10.0, 0.0], [-500.0, 200.0, 1.0]),
		] {
			let corridor = Corridor {
				from,
				to,
				radius: 40.0,
			};
			let mut cells = Cells::default();
			assert!(!cells.add(&corridor, 5));
			assert_eq!(cells.list, [] as [Cell; 0]);
			assert!(cells.add(&corridor, MOST_CELLS));
			let distinct: HashSet<Cell> = cells.list.iter().copied().collect();
			assert_eq!(cells.list.len(), distinct.len());
			for cell in &cells.list {
				assert!(corridor.distance(cell.map(middle)) <= 40.0 + HALF_CELL);
			}
			// A second time it has them all, and a wider one adds only the others.
			let count = distinct.len();
			assert!(cells.add(&corridor, count));
			assert_eq!(cells.list.len(), count);
			let wider = Corridor {
				radius: 90.0,
				..corridor
			};
			assert!(cells.add(&wider, MOST_CELLS));
			let mut whole = Cells::default();
			assert!(whole.add(&wider, MOST_CELLS));
			assert_eq!(whole.list.len(), cells.list.len());
			// Places all over the box around the line.
			for step in 0..40_000_u32 {
				let share = [0.754_877_666, 0.569_840_291, 0.438_579_021]
					.map(|part| (f64::from(step) * part).fract());
				let at = std::array::from_fn(|axis: usize| {
					let (low, high) = (from[axis].min(to[axis]), from[axis].max(to[axis]));
					low - 50.0 + share[axis] * (high - low + 100.0)
				});
				if corridor.distance(at) <= 40.0 {
					assert!(distinct.contains(&at.map(cell_at)), "{at:?}");
				}
			}
		}
	}

	#[test]
	fn a_cell_with_an_invalid_address_is_an_error() {
		let largest = (1_i64 << 55) - 1;
		Atlas::validate_addresses(&[]).unwrap();
		Atlas::validate_addresses(&[0, largest]).unwrap();
		for invalid in [-1, 1_i64 << 55, i64::MAX] {
			let error = Atlas::validate_addresses(&[0, invalid, largest]).unwrap_err();
			assert_eq!(
				error.to_string(),
				"invalid stored system address in route atlas"
			);
		}
	}
}
