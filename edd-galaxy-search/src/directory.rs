//! Systems by the start of their name or in an area of the map.
//!
//! Only names that the game did not generate are stored. For the others, the text
//! says where on the map a system can be: whole sectors, or a few cubes of them.
use crate::{Refused, SearchError, near::run, refuse_unless};
use anyhow::{Context, Result};
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	names::{Candidates, NamedPlace, address_of, starting_with},
};
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgConnection, Postgres, QueryBuilder, Row};
use std::{
	collections::{BTreeMap, HashMap},
	time::{Duration, Instant},
};

/// A good time to give [`find_by_name`] and [`find_in_area`]. When it is up, they answer
/// with what they have.
pub const DIRECTORY_TIME: Duration = Duration::from_secs(1);
/// Addresses to look up before reading the map.
const MOST_GUESSES: usize = 4096;
/// Cubes to read one by one. Beyond that, the whole sector is as good.
const MOST_CUBES: usize = 256;
/// Edge of a map cell in light-years, as in `galaxy.cell`.
const CELL: f64 = 32.0;
/// `galaxy.cell` tells places apart that are nearer to Sol than this along x and z.
const EDGE: f64 = 65_535.0;
const NAME: &str = "lower(galaxy.system_name(s.address, s.region, s.name))";

/// The systems that [`find_by_name`] or [`find_in_area`] found.
#[derive(Clone, Debug, Serialize)]
pub struct Listed {
	/// One JSON object for each system, with `address`, `name`, `position_ly` and
	/// `updated_at`, which is null if nobody knows it. The function says in which order.
	pub systems: Vec<Value>,
	/// Whether no other system matches. If not, there are more than the limit, or
	/// the time was up.
	pub search_complete: bool,
}

/// Finds systems whose names start with a text in any letter case, in the order of
/// their names.
///
/// If the text is already the whole name of a system, the search spends only a short time
/// on longer names that start the same. [`Listed::search_complete`] can then be false
/// although `time` was not up.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the text does not have 1 to 256 bytes or the limit
/// is not 1 to 100, and [`SearchError::Execution`] if the database fails.
pub async fn find_by_name(
	db: &mut PgConnection,
	prefix: &str,
	limit: usize,
	time: Duration,
) -> Result<Listed, SearchError> {
	check_limit(limit)?;
	let found = match_names(db, prefix, limit, time).await?;
	Ok(listed(db, &found.addresses, found.complete).await?)
}

/// Systems whose names start with a text.
pub(crate) struct Matches {
	/// In the order of their names.
	pub addresses: Vec<i64>,
	/// Whether these are all.
	pub complete: bool,
}

pub(crate) async fn match_names(
	db: &mut PgConnection,
	prefix: &str,
	limit: usize,
	time: Duration,
) -> Result<Matches> {
	let prefix = prefix.trim();
	refuse_unless!(
		!prefix.is_empty() && prefix.len() <= 256 && !prefix.contains('\0'),
		"the start of a name must have 1 to 256 bytes"
	);
	let mut search = NameSearch {
		pattern: pattern(prefix),
		// One more than that shows whether there are more.
		most: limit + 1,
		end: Instant::now() + time,
		names: HashMap::new(),
	};
	let in_time = search.run(db, prefix).await?;
	let mut names: Vec<_> = search.names.into_iter().collect();
	names.sort_unstable_by(|(a, x), (b, y)| x.cmp(y).then(a.cmp(b)));
	let complete = in_time && names.len() <= limit;
	names.truncate(limit);
	Ok(Matches {
		addresses: names.into_iter().map(|(address, _)| address).collect(),
		complete,
	})
}

/// A `LIKE` pattern for names that start with a text.
pub(crate) fn pattern(prefix: &str) -> String {
	let mut pattern = String::with_capacity(prefix.len() + 1);
	for letter in prefix.chars() {
		if matches!(letter, '%' | '_' | '\\') {
			pattern.push('\\');
		}
		pattern.push(letter);
	}
	pattern.push('%');
	pattern
}

struct NameSearch {
	pattern: String,
	/// Enough systems to stop.
	most: usize,
	end: Instant,
	/// Lowercase names by address.
	names: HashMap<i64, String>,
}

impl NameSearch {
	/// Returns whether every place was searched, or there are enough systems.
	async fn run(&mut self, db: &mut PgConnection, prefix: &str) -> Result<bool> {
		let mut query = QueryBuilder::new("SELECT s.address, ");
		query
			.push(NAME)
			.push(" AS name FROM galaxy.system AS s WHERE ");
		query.push("s.name IS NOT NULL AND ");
		self.like(&mut query, "lower(s.name)");
		query.push(" ORDER BY lower(s.name) USING ~<~");
		let mut in_time = self.add(db, query).await?;
		let places = starting_with(prefix);
		if self.is_done() || places.is_empty() {
			return Ok(in_time);
		}
		let (some_cubes, whole): (Vec<_>, Vec<_>) =
			places.into_iter().partition(|place| place.cubes.is_some());
		in_time &= self.guess(db, &some_cubes).await?;
		if let Some(address) = address_of(prefix)
			&& self.names.contains_key(&address.to_i64())
		{
			// The name is complete, so others that go on after it hardly matter.
			self.end = self.end.min(Instant::now() + Duration::from_millis(250));
		}
		for place in some_cubes {
			in_time &= self.read_cubes(db, &place).await?;
		}
		Ok(in_time & self.read_places(db, whole).await?)
	}

	fn is_done(&self) -> bool {
		self.names.len() >= self.most
	}

	fn like(&self, query: &mut QueryBuilder<Postgres>, name: &str) {
		query.push(name).push(" LIKE lower(");
		query.push_bind(self.pattern.clone()).push(")");
	}

	/// Adds what a statement finds. Returns whether it ended in time.
	async fn add(
		&mut self,
		db: &mut PgConnection,
		mut query: QueryBuilder<Postgres>,
	) -> Result<bool> {
		if self.is_done() {
			return Ok(true);
		}
		let left = self.end.saturating_duration_since(Instant::now());
		if left < Duration::from_millis(5) {
			return Ok(false);
		}
		query
			.push(" LIMIT ")
			.push_bind(i64::try_from(self.most).unwrap_or(i64::MAX));
		let Some(rows) = run(db, query, left).await? else {
			return Ok(false);
		};
		for row in rows {
			self.names
				.insert(row.try_get("address")?, row.try_get("name")?);
		}
		Ok(true)
	}

	/// Looks up the lowest numbers of each cube. Systems have consecutive numbers,
	/// so this finds most of them without reading the map.
	async fn guess(&mut self, db: &mut PgConnection, places: &[Candidates]) -> Result<bool> {
		let mut cubes: Vec<_> = places
			.iter()
			.flat_map(|place| {
				let region = region(place.place);
				let cubes = place.cubes.iter().flatten();
				cubes.map(move |cube| (cube.addresses(), region))
			})
			.take(MOST_GUESSES)
			.collect();
		let mut guesses = Vec::new();
		while !cubes.is_empty() && guesses.len() < MOST_GUESSES {
			cubes.retain_mut(|(addresses, region)| {
				let next = addresses.next();
				guesses.extend(next.map(|address| (address.to_i64(), *region)));
				next.is_some()
			});
		}
		guesses.truncate(MOST_GUESSES);
		let (first, rest) = guesses.split_at(guesses.len().min(MOST_GUESSES / 16));
		for guesses in [first, rest] {
			if guesses.is_empty() {
				continue;
			}
			let (addresses, regions): (Vec<i64>, Vec<Option<i16>>) =
				guesses.iter().copied().unzip();
			let mut query = QueryBuilder::new("SELECT s.address, ");
			query.push(NAME).push(" AS name FROM unnest(");
			query.push_bind(addresses).push("::bigint[], ");
			query.push_bind(regions).push(
				"::smallint[]) AS g (address, region) JOIN galaxy.system AS s ON s.address = g.address
				WHERE s.name IS NULL AND s.region IS NOT DISTINCT FROM g.region",
			);
			if !self.add(db, query).await? {
				return Ok(false);
			}
		}
		Ok(true)
	}

	/// Reads the part of the map that some cubes of a place take up.
	async fn read_cubes(&mut self, db: &mut PgConnection, place: &Candidates) -> Result<bool> {
		let mut cubes: Vec<Cube> = place
			.cubes
			.iter()
			.flatten()
			.map(|numbered| numbered.cube)
			.collect();
		// The address of a system begins with its cube, so most of the others can be
		// left out without making up their names.
		let starts: Vec<i64> = cubes
			.iter()
			.filter_map(|&cube| SystemAddress::from_parts(cube, 0))
			.map(SystemAddress::to_i64)
			.collect();
		match place.place {
			NamedPlace::Sector(sector) if cubes.len() > MOST_CUBES => cubes = vec![sector.cube()],
			NamedPlace::Region(id) if cubes.len() > MOST_CUBES => {
				return self.read_regions(db, vec![id.0]).await;
			}
			_ => {}
		}
		let mut query = self.read_map(&cubes, region(place.place));
		query.push(" AND s.address & (1::bigint << 44 - 3 * (s.address & 7)::integer) - 1 = ANY(");
		query.push_bind(starts).push(")");
		self.add(db, query).await
	}

	/// Reads whole sectors and regions.
	async fn read_places(
		&mut self,
		db: &mut PgConnection,
		places: Vec<Candidates>,
	) -> Result<bool> {
		let (mut regions, mut sectors) = (Vec::new(), Vec::new());
		for place in places {
			match place.place {
				NamedPlace::Sector(sector) => sectors.push(sector.cube()),
				NamedPlace::Region(id) => regions.push(id.0),
			}
		}
		let mut in_time = true;
		let mut sectors = &sectors[..];
		let mut batch = 1;
		while in_time && !sectors.is_empty() && !self.is_done() {
			let (some, rest) = sectors.split_at(batch.min(sectors.len()));
			let query = self.read_map(some, None);
			in_time = self.add(db, query).await?;
			sectors = rest;
			batch = (batch * 2).min(8);
		}
		// Regions come last, because without their index this takes all the time.
		Ok(in_time && (regions.is_empty() || self.read_regions(db, regions).await?))
	}

	async fn read_regions(&mut self, db: &mut PgConnection, regions: Vec<i16>) -> Result<bool> {
		let mut query = QueryBuilder::new("SELECT s.address, ");
		query
			.push(NAME)
			.push(" AS name FROM galaxy.system AS s WHERE ");
		query.push("s.region IS NOT NULL AND s.region = ANY(");
		query.push_bind(regions).push(") AND ");
		self.like(&mut query, NAME);
		self.add(db, query).await
	}

	/// The generated names in a part of the map.
	fn read_map(&self, cubes: &[Cube], region: Option<i16>) -> QueryBuilder<Postgres> {
		let mut query = QueryBuilder::new("SELECT s.address, ");
		query.push(NAME).push(" AS name FROM ");
		push_cells(&mut query, cells_of(cubes));
		query.push(" WHERE s.name IS NULL AND s.region IS NOT DISTINCT FROM ");
		query.push_bind(region).push("::smallint AND ");
		self.like(&mut query, NAME);
		query
	}
}

fn region(place: NamedPlace) -> Option<i16> {
	match place {
		NamedPlace::Sector(_) => None,
		NamedPlace::Region(id) => Some(id.0),
	}
}

/// Finds systems in an area of the map at any height, the nearest to its center on
/// the plane of the galaxy first.
///
/// The area is `[low x, low z, high x, high z]` in light-years from Sol, and its edges
/// belong to it.
///
/// # Errors
/// Returns [`SearchError::Refused`] if a low number of the area is not below the high one
/// or the limit is not 1 to 100, and [`SearchError::Execution`] if the database fails.
pub async fn find_in_area(
	db: &mut PgConnection,
	area: [f64; 4],
	limit: usize,
	time: Duration,
) -> Result<Listed, SearchError> {
	check_limit(limit)?;
	let [x0, z0, x1, z1] = area;
	refuse_unless!(
		area.iter().all(|at| at.is_finite()) && x0 < x1 && z0 < z1,
		"the area needs a low and a high x and z"
	);
	let end = Instant::now() + time;
	let area = area.map(|at| at.clamp(-EDGE, EDGE));
	let [x0, z0, x1, z1] = area;
	let (x, z) = (f64::midpoint(x0, x1), f64::midpoint(z0, z1));
	// How far along x or z the farthest place of the area is.
	let whole = (x1 - x).max(z1 - z);
	let most = limit + 1;
	let mut found: Vec<(f64, i64)> = Vec::new();
	let (mut inner, mut outer) = (0.0_f64, CELL / 2.0);
	let mut complete = false;
	while !complete {
		// Most systems are near the plane. Within a few hundred light-years it pays
		// to read no higher than wide.
		let is_flat = outer > 256.0;
		let cells = ring(
			area,
			[x, z],
			if is_flat { inner } else { 0.0 },
			outer,
			is_flat,
		);
		let mut query = QueryBuilder::new("SELECT s.address, ");
		push_distance(&mut query, x, z);
		query.push(" AS distance FROM ");
		push_cells(&mut query, cells);
		for (condition, bound) in [
			(" WHERE s.x >= ", x0),
			(" AND s.x <= ", x1),
			(" AND s.z >= ", z0),
			(" AND s.z <= ", z1),
		] {
			query.push(condition).push_bind(bound).push("::float8");
		}
		if !is_flat {
			query.push(" AND ");
			push_distance(&mut query, x, z);
			query.push(" <= ").push_bind(outer);
		}
		query.push(" ORDER BY distance, s.address LIMIT ");
		query.push_bind(i64::try_from(most).context("a limit")?);
		let left = end.saturating_duration_since(Instant::now());
		if left < Duration::from_millis(5) {
			break;
		}
		let Some(rows) = run(db, query, left).await? else {
			break;
		};
		for row in rows {
			found.push((row.try_get("distance")?, row.try_get("address")?));
		}
		found.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
		found.dedup_by_key(|(_, address)| *address);
		found.truncate(most);
		// Systems that are farther up can be nearer than those that a later step
		// finds, but not nearer than `outer`.
		complete = (is_flat && outer >= whole)
			|| found
				.get(limit)
				.is_some_and(|(distance, _)| *distance <= outer);
		inner = if is_flat { outer } else { 0.0 };
		outer *= 2.0;
	}
	let complete = complete && found.len() <= limit;
	let addresses: Vec<i64> = found
		.into_iter()
		.take(limit)
		.map(|(_, address)| address)
		.collect();
	Ok(listed(db, &addresses, complete).await?)
}

fn push_distance(query: &mut QueryBuilder<Postgres>, x: f64, z: f64) {
	query.push("sqrt((s.x - ").push_bind(x);
	query.push("::float8) ^ 2 + s.y::float8 ^ 2 + (s.z - ");
	query.push_bind(z).push("::float8) ^ 2)");
}

fn check_limit(limit: usize) -> Result<(), Refused> {
	refuse_unless!((1..=100).contains(&limit), "the limit must be 1 to 100");
	Ok(())
}

/// The rows of a directory, in the order of the addresses.
async fn listed(db: &mut PgConnection, addresses: &[i64], complete: bool) -> Result<Listed> {
	let systems = sqlx::query_scalar(
		"SELECT jsonb_build_object(
			'address', s.address::text,
			'name', galaxy.system_name(s.address, s.region, s.name),
			'position_ly', jsonb_build_array(s.x, s.y, s.z),
			'updated_at', s.updated_at)
		FROM unnest($1::bigint[]) WITH ORDINALITY AS a (address, place)
		JOIN galaxy.system AS s ON s.address = a.address ORDER BY a.place",
	)
	.bind(addresses)
	.fetch_all(db)
	.await?;
	Ok(Listed {
		systems,
		search_complete: complete,
	})
}

/// Columns of cells, each with the lowest and the highest along y.
type Columns = BTreeMap<(i32, i32), Vec<(i32, i32)>>;

#[expect(
	clippy::cast_possible_truncation,
	reason = "every place in the galaxy has a small cell number"
)]
fn cell(at: f64) -> i32 {
	(at / CELL).floor() as i32
}

/// The numbers of the cells that some cubes touch, as ranges that don't overlap.
fn cells_of(cubes: &[Cube]) -> Vec<(i32, i32)> {
	cells_between(
		cubes
			.iter()
			.map(|cube| (cube.corner_ly(), cube.far_corner_ly())),
	)
}

/// [`cells_of`] for boxes with a low and a high corner in light-years.
pub(crate) fn cells_between(
	boxes: impl IntoIterator<Item = ([f64; 3], [f64; 3])>,
) -> Vec<(i32, i32)> {
	let mut columns = Columns::new();
	for (low, high) in boxes {
		let (low, high) = (low.map(cell), high.map(cell));
		for x in low[0]..=high[0] {
			for z in low[2]..=high[2] {
				columns.entry((x, z)).or_default().push((low[1], high[1]));
			}
		}
	}
	let mut cells = Vec::new();
	for ((x, z), mut heights) in columns {
		heights.sort_unstable();
		let mut last: Option<(i32, i32)> = None;
		for (low, high) in heights {
			match &mut last {
				Some((_, top)) if low <= *top + 1 => *top = high.max(*top),
				_ => {
					push_column(&mut cells, x, z, last.replace((low, high)));
				}
			}
		}
		push_column(&mut cells, x, z, last);
	}
	cells
}

/// Adds the numbers of a column. They start again at 128 cells above the plane.
fn push_column(cells: &mut Vec<(i32, i32)>, x: i32, z: i32, heights: Option<(i32, i32)>) {
	let Some((low, high)) = heights else {
		return;
	};
	let base = ((x & 4095) << 20) | ((z & 4095) << 8);
	if high - low >= 255 {
		cells.push((base, base | 255));
		return;
	}
	let (low, high) = ((low + 128) & 255, (high + 128) & 255);
	if low <= high {
		cells.push((base | low, base | high));
	} else {
		cells.push((base | low, base | 255));
		cells.push((base, base | high));
	}
}

/// The cells of an area that are between two distances from a point, along x or z.
/// They reach as far up and down as out, or all the way if `is_flat`.
fn ring(
	[x0, z0, x1, z1]: [f64; 4],
	[x, z]: [f64; 2],
	inner: f64,
	outer: f64,
	is_flat: bool,
) -> Vec<(i32, i32)> {
	let span = |at: f64, reach: f64, low: f64, high: f64| {
		(cell((at - reach).max(low)), cell((at + reach).min(high)))
	};
	let (from_x, to_x) = span(x, outer, x0, x1);
	let (from_z, to_z) = span(z, outer, z0, z1);
	let mut cells = Vec::new();
	if !is_flat {
		for x in from_x..=to_x {
			for z in from_z..=to_z {
				push_column(&mut cells, x, z, Some((cell(-outer), cell(outer))));
			}
		}
		return cells;
	}
	let (known_x, known_z) = (span(x, inner, x0, x1), span(z, inner, z0, z1));
	for x in from_x..=to_x {
		if inner > 0.0 && (known_x.0..=known_x.1).contains(&x) {
			push_slab(&mut cells, x, from_z, known_z.0 - 1);
			push_slab(&mut cells, x, known_z.1 + 1, to_z);
		} else {
			push_slab(&mut cells, x, from_z, to_z);
		}
	}
	cells
}

/// Adds the numbers of whole columns side by side. They start again at z = 0.
fn push_slab(cells: &mut Vec<(i32, i32)>, x: i32, from: i32, to: i32) {
	let number = |z: i32, y: i32| ((x & 4095) << 20) | ((z & 4095) << 8) | y;
	for (from, to) in [(from, to.min(-1)), (from.max(0), to)] {
		if from <= to {
			cells.push((number(from, 0), number(to, 255)));
		}
	}
}

/// Adds the systems `s` in some ranges of cells.
pub(crate) fn push_cells(query: &mut QueryBuilder<Postgres>, cells: Vec<(i32, i32)>) {
	let (first, last): (Vec<i32>, Vec<i32>) = cells.into_iter().unzip();
	query.push("unnest(").push_bind(first).push("::integer[], ");
	query.push_bind(last).push(
		"::integer[]) AS c (first, last) JOIN galaxy.system AS s
			ON galaxy.cell(s.x, s.y, s.z) BETWEEN c.first AND c.last",
	);
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::collections::BTreeSet;

	fn all(ranges: &[(i32, i32)]) -> Vec<i32> {
		let mut cells: Vec<i32> = ranges
			.iter()
			.flat_map(|&(first, last)| first..=last)
			.collect();
		cells.sort_unstable();
		cells
	}

	#[test]
	fn cubes_give_each_of_their_cells_once() {
		let small = Cube::new(3, [624, 512, 301]).unwrap();
		let sector = small.sector().cube();
		let cells = all(&cells_of(&[small]));
		let distinct: BTreeSet<i32> = cells.iter().copied().collect();
		assert_eq!(cells.len(), distinct.len());
		// 80 light-years touch three or four cells along each axis.
		assert!((27..=64).contains(&cells.len()), "{}", cells.len());
		let both = all(&cells_of(&[small, sector]));
		assert_eq!(both, all(&cells_of(&[sector])));
		assert!(distinct.iter().all(|cell| both.binary_search(cell).is_ok()));
	}

	#[test]
	fn rings_cover_an_area_once() {
		let area = [-3000.0, -500.0, 1000.0, 2500.0];
		let center = [-1000.0, 1000.0];
		let whole = all(&ring(area, center, 0.0, 5000.0, true));
		let mut parts = Vec::new();
		for (inner, outer) in [(0.0, 512.0), (512.0, 1024.0), (1024.0, 2048.0)] {
			parts.extend(all(&ring(area, center, inner, outer, true)));
		}
		parts.sort_unstable();
		assert_eq!(parts, whole);
		assert_eq!(whole.len(), 126 * 95 * 256);
	}
}
