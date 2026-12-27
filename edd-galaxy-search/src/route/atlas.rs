//! The part of the galaxy that a request for routes has read. Every map cell is read
//! once, also if several legs need it.
use super::graph::Star;
use crate::{
	measure,
	near::{CELL, MIN_SHELL_TIME, number, run},
};
use anyhow::Result;
use sqlx::{PgConnection, QueryBuilder, Row};
use std::{collections::HashSet, time::Instant};

/// About the most systems to read for one request.
const MOST_SYSTEMS: usize = 300_000;
/// The most cells to look at for one request.
const MOST_CELLS: usize = 80_000;
/// How many cells one statement reads.
const BATCH: usize = 2_048;
/// Half the diagonal of a cell.
const HALF_CELL: f64 = CELL * 0.866_025_5;

/// A map cell by its place in each direction, not by the number that it has in the
/// index, which far apart cells share.
type Cell = [i32; 3];

#[derive(Default)]
pub(super) struct Atlas {
	/// The most systems to read from one cell. In a cell with more, any of them are
	/// enough to find a way through, and the others stay unread.
	most_per_cell: usize,
	cells: HashSet<Cell>,
	pub stars: Vec<Star>,
	/// Cells that have more systems than were read.
	pub crowded: usize,
}

/// How reading some cells ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Read {
	Done,
	OutOfTime,
	/// There are more systems than one request may read.
	TooMany,
	/// There are more cells than one request may look at. None of them was read.
	TooWide,
}

impl Atlas {
	pub(super) fn new(most_per_cell: usize) -> Self {
		Self {
			most_per_cell,
			..Self::default()
		}
	}

	/// Reads those of some cells that are not read yet. An answer can do without what
	/// is `extra`, so that is left alone if it is likely to be too much.
	pub(super) async fn read(
		&mut self,
		db: &mut PgConnection,
		cells: impl IntoIterator<Item = Cell>,
		extra: bool,
		end: Instant,
	) -> Result<Read> {
		let mut cells: Vec<Cell> = cells
			.into_iter()
			.filter(|cell| !self.cells.contains(cell))
			.collect();
		cells.sort_unstable();
		cells.dedup();
		if self.cells.len() + cells.len() > MOST_CELLS {
			return Ok(Read::TooWide);
		}
		// As many as the cells so far had.
		let expected = self.stars.len() * cells.len() / self.cells.len().max(1);
		if extra && self.stars.len() + expected > MOST_SYSTEMS {
			return Ok(Read::TooMany);
		}
		let mut cells = &cells[..];
		while !cells.is_empty() {
			let room = MOST_SYSTEMS.saturating_sub(self.stars.len());
			if room == 0 {
				return Ok(Read::TooMany);
			}
			// So a statement cannot go far over the limit, however full the cells are.
			let batch = (room / self.most_per_cell).clamp(64, BATCH);
			let (some, rest) = cells.split_at(batch.min(cells.len()));
			let left = end.saturating_duration_since(Instant::now());
			if left < MIN_SHELL_TIME {
				return Ok(Read::OutOfTime);
			}
			measure::shell();
			let Some(rows) = run(db, self.statement(some), left).await? else {
				return Ok(Read::OutOfTime);
			};
			for row in rows {
				let place: i64 = row.try_get("place")?;
				let addresses: Vec<i64> = row.try_get("addresses")?;
				let [x, y, z] = ["x", "y", "z"].map(|axis| row.try_get::<Vec<f32>, _>(axis));
				let (x, y, z) = (x?, y?, z?);
				let classes: Vec<i16> = row.try_get("classes")?;
				let cell = usize::try_from(place - 1)
					.ok()
					.and_then(|place| some.get(place));
				self.crowded += usize::from(addresses.len() > self.most_per_cell);
				let found = addresses
					.into_iter()
					.zip(classes)
					.zip(x.into_iter().zip(y).zip(z));
				self.stars.extend(
					found
						.map(|((address, class), ((x, y), z))| Star {
							address,
							at: [x, y, z],
							class,
						})
						.filter(|star| cell == Some(&star.at.map(|at| cell_at(f64::from(at)))))
						.take(self.most_per_cell),
				);
			}
			self.cells.extend(some);
			cells = rest;
		}
		Ok(Read::Done)
	}

	/// The systems of each cell as one row, which is much smaller than a row for each.
	fn statement(&self, cells: &[Cell]) -> QueryBuilder<sqlx::Postgres> {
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
		query.push_bind(i64::try_from(self.most_per_cell + 1).unwrap_or(i64::MAX));
		query.push(") AS n) AS f WHERE f.addresses IS NOT NULL");
		query
	}
}

#[expect(
	clippy::cast_possible_truncation,
	reason = "every place in the galaxy has a small cell number"
)]
fn cell_at(at: f64) -> i32 {
	(at / CELL).floor() as i32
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

	/// Every cell that has a part in the corridor, and some that only come close.
	pub(super) fn cells(&self) -> Vec<Cell> {
		let reach = self.radius + HALF_CELL;
		let mut cells = Vec::new();
		// The middles that a cell can have along an axis, if it is near the part of the
		// line between two shares of its length.
		let near = |axis: usize, (first, last): (f64, f64)| {
			let at = |share: f64| self.from[axis] + share * (self.to[axis] - self.from[axis]);
			let (low, high) = (at(first).min(at(last)), at(first).max(at(last)));
			cell_at(low - reach)..=cell_at(high + reach)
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
		for x in near(0, (0.0, 1.0)) {
			let line = part(0, x, (0.0, 1.0));
			if line.0 > line.1 {
				continue;
			}
			for z in near(2, line) {
				let line = part(2, z, line);
				if line.0 > line.1 {
					continue;
				}
				for y in near(1, line) {
					// The numbers of the index begin again beyond that.
					if (-128..128).contains(&y)
						&& self.distance([middle(x), middle(y), middle(z)]) <= reach
					{
						cells.push([x, y, z]);
					}
				}
			}
		}
		cells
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
			let cells = corridor.cells();
			let distinct: HashSet<Cell> = cells.iter().copied().collect();
			assert_eq!(cells.len(), distinct.len());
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
}
