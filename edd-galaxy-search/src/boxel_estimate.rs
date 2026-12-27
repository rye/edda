//! How many systems are missing in the records of a region, boxel by boxel.
//!
//! A boxel is a [`Cube`] of the galaxy with the systems of one size class. The
//! estimate of one comes from its neighbors of the same class, so it also works
//! where nothing is known. It says where to look, not what is there: it is never
//! stored, and it is no part of any count of known systems.
//!
//! Every system has one address, which belongs to one boxel of one class. So boxels
//! of different classes share their space but no system, and their expected numbers
//! can be added.
use crate::{directory::push_cubes, near::run, refuse};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use edd_galaxy_model::address::{Cube, SystemAddress};
use model::{Area, Sequence, reach};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, QueryBuilder, Row, types::Json};
use std::time::{Duration, Instant};

#[cfg(test)]
mod backtest;
mod model;
#[cfg(test)]
mod tests;

pub use model::{Confidence, Estimate, Evidence, MODEL, Outcome, Range, Reason};

/// The most boxels in one answer.
pub const MOST_BOXELS: usize = 512;
/// The most columns of map cells to read for one answer. A cell is 32 light-years
/// wide.
const MOST_COLUMNS: f64 = 16_384.0;
const CELL: f64 = 32.0;
/// Less time than this is not worth a statement.
const MIN_TIME: Duration = Duration::from_millis(5);

/// A box in the galaxy, in light-years from Sol as `[x, y, z]`.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Bounds {
	/// The corner with the lowest coordinates.
	pub low_ly: [f64; 3],
	/// The corner with the highest coordinates.
	pub high_ly: [f64; 3],
}

/// Which boxels to estimate.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct EstimateSearch {
	/// Every boxel that has space in this box, as a whole.
	pub bounds: Bounds,
	/// The size class, `a` to `h`, as in the names of systems. An edge of `a` is 10
	/// light-years, and each class doubles it.
	pub size_class: char,
}

/// The boxels of a request, from low to high x, then y, then z.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Estimates {
	pub boxels: Vec<BoxelEstimate>,
	pub totals: Totals,
	/// Which version of the calculation this is. The same version gives the same
	/// numbers for the same records.
	pub model: u32,
	/// The records of this time were read. `None` if they were not.
	pub read_at: Option<DateTime<Utc>>,
	/// The newest report among the systems that were read, neighbors included.
	pub newest_report_at: Option<DateTime<Utc>>,
	pub note: &'static str,
}

/// Sums over the boxels of an answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Totals {
	/// Boxels with an estimate. The sums of expected systems are about these alone.
	pub estimated: u64,
	pub insufficient: u64,
	pub unavailable: u64,
	pub known_systems: u64,
	/// In every boxel that was read, also those without an estimate.
	pub numbered_gaps: u64,
	pub expected_beyond_numbers: f64,
	pub expected_additional: f64,
}

/// One boxel with what is known and what is estimated.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BoxelEstimate {
	/// The address that number zero of the boxel has or would have, as a decimal
	/// string. It identifies the boxel among all classes.
	pub first_address: String,
	pub size_class: char,
	pub bounds: Bounds,
	/// `None` if the records were not read. Zero means that they have no system.
	pub known_systems: Option<u64>,
	/// `None` if no system is known.
	pub highest_number: Option<u64>,
	/// Numbers below the highest without a known system.
	pub numbered_gaps: Option<u64>,
	#[serde(flatten)]
	pub outcome: Outcome,
}

const NOTE: &str = "Estimates from the numbering and density of reported systems nearby, not \
	reports. No known systems does not mean empty, and insufficient or unavailable does not mean \
	low. numbered_gaps are part of additional: add only beyond_numbers to gaps that you count \
	yourself.";

/// Estimates how many systems of some boxels nobody reported.
///
/// If the records cannot be read in the time, every boxel is [`Outcome::Unavailable`].
///
/// # Errors
/// Returns [`crate::Refused`] if the request makes no sense or is too large, and
/// other errors if the database fails.
pub async fn estimate_missing(
	db: &mut PgConnection,
	request: &EstimateSearch,
	time: Duration,
) -> Result<Estimates> {
	let scope = Scope::new(request)?;
	Ok(match read(db, &scope, time).await? {
		Some(records) => {
			let area = Area::new(scope.size, scope.read.0, scope.read.1, records.sequences);
			Estimates {
				read_at: Some(records.read_at),
				newest_report_at: records.newest_report_at,
				..scope.answer(Some(&area))
			}
		}
		None => scope.answer(None),
	})
}

/// Which boxels a request is about, and which ones to read for that. Both are the
/// lowest and the highest cube of the class.
struct Scope {
	size: u8,
	wanted: ([u16; 3], [u16; 3]),
	read: ([u16; 3], [u16; 3]),
}

impl Scope {
	fn new(request: &EstimateSearch) -> Result<Self> {
		let Bounds { low_ly, high_ly } = request.bounds;
		let size = match request.size_class {
			class @ 'a'..='h' => class as u8 - b'a',
			_ => return Err(refuse("size_class must be a letter from a to h")),
		};
		ensure!(
			(0..3).all(|axis| low_ly[axis] < high_ly[axis]),
			refuse("each edge of the bounds must be longer than 0")
		);
		let origin = Cube::new(size, [0; 3]).context("the first cube")?;
		let steps = |axis: usize, at: f64| (at - origin.corner_ly()[axis]) / origin.edge_ly();
		let low = std::array::from_fn(|axis| steps(axis, low_ly[axis]).floor());
		// The bounds of a boxel touch the next one, but have no space in it.
		let high = std::array::from_fn(|axis| steps(axis, high_ly[axis]).ceil() - 1.0);
		let (Some(low), Some(high)) = (position(size, low), position(size, high)) else {
			return Err(refuse("the bounds are not in the galaxy"));
		};
		let boxels: usize = (0..3)
			.map(|axis| usize::from(high[axis] - low[axis]) + 1)
			.product();
		let reach = reach(size);
		// Whole boxels of the class above, because the model uses their numbers too.
		let odd = u16::from(size < 7);
		let first = std::array::from_fn(|axis| low[axis].saturating_sub(reach[axis]) & !odd);
		let mut last = std::array::from_fn(|axis| (high[axis] + reach[axis]) | odd);
		for axis in 0..3 {
			let is_in_grid = |at: u16| {
				let mut position = [0; 3];
				position[axis] = at;
				Cube::new(size, position).is_some()
			};
			while !is_in_grid(last[axis]) {
				last[axis] -= 1;
			}
		}
		let columns: f64 = [0, 2]
			.map(|axis| f64::from(last[axis] - first[axis] + 1) * origin.edge_ly() / CELL + 1.0)
			.iter()
			.product();
		ensure!(
			boxels <= MOST_BOXELS && columns <= MOST_COLUMNS,
			refuse(format!(
				"the bounds have {boxels} boxels of class {}, and with their neighbors they are too \
				large to read: ask for a smaller part, at most {MOST_BOXELS} boxels",
				request.size_class
			))
		);
		Ok(Self {
			size,
			wanted: (low, high),
			read: (first, last),
		})
	}

	fn cubes((low, high): ([u16; 3], [u16; 3]), size: u8) -> impl Iterator<Item = Cube> {
		let [xs, ys, zs] = std::array::from_fn(|axis| low[axis]..=high[axis]);
		xs.flat_map(move |x| {
			let zs = zs.clone();
			ys.clone()
				.flat_map(move |y| zs.clone().map(move |z| [x, y, z]))
		})
		.filter_map(move |position| Cube::new(size, position))
	}

	fn answer(&self, area: Option<&Area>) -> Estimates {
		let mut totals = Totals::default();
		let boxels = Self::cubes(self.wanted, self.size)
			.filter_map(|cube| {
				let outcome = area.map_or(Outcome::Unavailable, |area| area.estimate(cube));
				let sequence = area.map(|area| area.sequence(cube));
				match outcome {
					Outcome::Estimated(estimate) => {
						totals.estimated += 1;
						totals.expected_beyond_numbers += estimate.beyond_numbers.expected;
						totals.expected_additional += estimate.additional.expected;
					}
					Outcome::Insufficient { .. } => totals.insufficient += 1,
					Outcome::Unavailable => totals.unavailable += 1,
				}
				totals.known_systems += sequence.map_or(0, |found| found.known);
				totals.numbered_gaps += sequence.map_or(0, Sequence::gaps);
				Some(BoxelEstimate {
					first_address: SystemAddress::from_parts(cube, 0)?.to_string(),
					size_class: char::from(b'a' + self.size),
					bounds: Bounds {
						low_ly: cube.corner_ly(),
						high_ly: cube.far_corner_ly(),
					},
					known_systems: sequence.map(|found| found.known),
					highest_number: sequence
						.filter(|found| found.known > 0)
						.map(|found| found.highest),
					numbered_gaps: sequence.map(Sequence::gaps),
					outcome,
				})
			})
			.collect();
		Estimates {
			boxels,
			totals,
			model: MODEL,
			read_at: None,
			newest_report_at: None,
			note: NOTE,
		}
	}
}

/// The cube at so many edges from the first one, if the grid has it.
fn position(size: u8, steps: [f64; 3]) -> Option<[u16; 3]> {
	let mut position = [0; 3];
	for (at, steps) in position.iter_mut().zip(steps) {
		if !(0.0..=f64::from(u16::MAX)).contains(&steps) {
			return None;
		}
		#[expect(
			clippy::cast_possible_truncation,
			clippy::cast_sign_loss,
			reason = "a whole number in the range of the type"
		)]
		let steps = steps as u16;
		*at = steps;
	}
	Cube::new(size, position).map(Cube::position)
}

/// What the store has about the boxels of a scope and their neighbors.
struct Records {
	sequences: Vec<(Cube, Sequence)>,
	read_at: DateTime<Utc>,
	newest_report_at: Option<DateTime<Utc>>,
}

/// Reads the known systems, or returns nothing if that takes too long. A part of
/// them would look like a thin region, so there are no partial answers.
async fn read(db: &mut PgConnection, scope: &Scope, time: Duration) -> Result<Option<Records>> {
	let end = Instant::now() + time;
	// Before the statement, so it has every report that was stored by then.
	let Json(read_at) = sqlx::query_scalar("SELECT to_jsonb(now())")
		.fetch_one(&mut *db)
		.await?;
	let time = end.saturating_duration_since(Instant::now());
	if time < MIN_TIME {
		return Ok(None);
	}
	let mut query = QueryBuilder::new(
		"SELECT max(s.address) AS highest, count(*) AS systems, to_jsonb(max(s.updated_at)) AS newest FROM ",
	);
	let cubes: Vec<_> = Scope::cubes(scope.read, scope.size).collect();
	push_cubes(&mut query, &cubes);
	// The model uses two smaller classes and the next larger one.
	query.push(" WHERE s.address & 7 BETWEEN ");
	query.push_bind(i64::from(scope.size.saturating_sub(2)));
	query.push(" AND ");
	query.push_bind(i64::from(scope.size.min(6) + 1));
	// The low bits of an address are its boxel, so the highest address of a boxel
	// has the highest number.
	query.push(" GROUP BY s.address & (1::bigint << 44 - 3 * (s.address & 7)::integer) - 1");
	let Some(rows) = run(db, query, time).await? else {
		return Ok(None);
	};
	let mut records = Records {
		sequences: Vec::with_capacity(rows.len()),
		read_at,
		newest_report_at: None,
	};
	for row in rows {
		let (cube, highest) = SystemAddress::from_i64(row.try_get("highest")?)
			.context("a stored address is not one of a system")?
			.parts();
		// The cells of the map reach over the edges of the boxels, so of those
		// outside only some systems were read.
		let is_whole = (0..3).all(|axis| {
			let at = u32::from(cube.position()[axis]) << cube.size();
			let edge = |at: u16| u32::from(at) << scope.size;
			(edge(scope.read.0[axis])..edge(scope.read.1[axis]) + (1 << scope.size)).contains(&at)
		});
		if !is_whole {
			continue;
		}
		let known = row.try_get::<i64, _>("systems")?.try_into()?;
		records.sequences.push((cube, Sequence { known, highest }));
		let newest: Option<Json<DateTime<Utc>>> = row.try_get("newest")?;
		records.newest_report_at = records.newest_report_at.max(newest.map(|Json(at)| at));
	}
	Ok(Some(records))
}
