//! Explorer tile formats 1 to 3, quadtree geometry and an in-memory pyramid builder.
//!
//! docs/design/GALAXY-EXPLORER.md describes them under "Tile pyramid", "Tile format 1",
//! "Tile format 2", "Tile format 3", "Age buckets" and "Manifest". Pure except for gzip:
//! no database access.
use anyhow::{Context, Result, bail, ensure};
use chrono::{Months, NaiveDate};
use flate2::{Compression, bufread::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};

pub mod v2;
pub mod v3;

pub const FORMAT: i16 = 1;
pub const HEADER_BYTES: usize = 32;
pub const GRID: u32 = 64;
pub const GRID_CELLS: usize = 4096;
pub const BUCKETS: usize = 13;
pub const UNKNOWN_BUCKET: usize = 12;
pub const UNKNOWN_DAY: u16 = u16::MAX;
pub const MAX_LEVEL: u8 = 13;
/// A node with more systems than this is split, unless it is at [`MAX_LEVEL`].
pub const LEAF_CAP: usize = 4096;
/// The most records that the format allows in a leaf. A leaf at [`MAX_LEVEL`]
/// with more systems counts them all, but keeps only the lowest addresses.
pub const MAX_LEAF_RECORDS: usize = 262_144;
pub const LEAF_RECORD_BYTES: usize = 23;
pub const AGGREGATE_RECORD_BYTES: usize = 16 + 4 * BUCKETS;
pub const ROOT_X0: f64 = -65_536.;
pub const ROOT_Z0: f64 = -32_768.;
pub const ROOT_EDGE: f64 = 131_072.;
pub const AGE_MONTHS: [u32; BUCKETS - 2] = [1, 2, 3, 4, 6, 9, 12, 18, 24, 36, 60];
pub const DAY_EPOCH: &str = "2014-01-01T00:00:00Z";
/// Level 13 cells are 0.25 ly, so the root square is 2^19 fine cells wide.
pub const FINE_BITS: u32 = 19;
/// The scan partitions systems by level-6 tile (2,048 ly squares).
pub const PARTITION_LEVEL: u8 = 6;
pub const PARTITIONS: usize = 1 << (2 * PARTITION_LEVEL);
/// Largest uncompressed tile: a full leaf at the record limit.
pub const MAX_RAW_BYTES: usize = HEADER_BYTES + LEAF_RECORD_BYTES * MAX_LEAF_RECORDS;
/// One gzip member with headroom for DEFLATE overhead on incompressible leaves.
pub const MAX_PAYLOAD_BYTES: usize = MAX_RAW_BYTES + 65_536;
const MAGIC: &[u8; 4] = b"EGT1";
/// The leaf flags of formats 1 and 2.
const POPULATION_FLAGS: u8 = 3;

/// Tile `(level, x, z)` of the X/Z quadtree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TileId {
	pub level: u8,
	pub x: u32,
	pub z: u32,
}

impl TileId {
	pub const ROOT: Self = Self {
		level: 0,
		x: 0,
		z: 0,
	};

	/// Child `i = dz·2 + dx`.
	#[must_use]
	pub fn child(self, i: u8) -> Self {
		Self {
			level: self.level + 1,
			x: 2 * self.x + u32::from(i & 1),
			z: 2 * self.z + u32::from(i >> 1),
		}
	}

	/// The tile at `level` holding a fine cell.
	#[must_use]
	pub fn of_fine(level: u8, fine: Fine) -> Self {
		let shift = FINE_BITS - u32::from(level);
		Self {
			level,
			x: fine.x >> shift,
			z: fine.z >> shift,
		}
	}

	/// Index of the level-6 partition this tile lies in, for levels 6 and deeper.
	#[must_use]
	pub fn partition(self) -> Option<u16> {
		let shift = self.level.checked_sub(PARTITION_LEVEL)?;
		u16::try_from(((self.z >> shift) << PARTITION_LEVEL) | (self.x >> shift)).ok()
	}

	/// Level-6 tile of a partition index.
	#[must_use]
	pub fn of_partition(partition: u16) -> Self {
		let side = 1u32 << PARTITION_LEVEL;
		Self {
			level: PARTITION_LEVEL,
			x: u32::from(partition) % side,
			z: u32::from(partition) / side,
		}
	}

	fn valid(self) -> bool {
		self.level <= MAX_LEVEL && self.x >> self.level == 0 && self.z >> self.level == 0
	}
}

/// Global coordinates of a level-13 (0.25 ly) cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fine {
	pub x: u32,
	pub z: u32,
}

impl Fine {
	/// The fine cell holding X/Z, or `None` outside the root square.
	#[must_use]
	pub fn locate(x: f32, z: f32) -> Option<Self> {
		let axis = |value: f32, origin: f64| {
			let cell = ((f64::from(value) - origin) * 4.).floor();
			#[expect(
				clippy::cast_possible_truncation,
				clippy::cast_sign_loss,
				reason = "the range is checked first"
			)]
			(cell >= 0. && cell < f64::from(1u32 << FINE_BITS)).then_some(cell as u32)
		};
		Some(Self {
			x: axis(x, ROOT_X0)?,
			z: axis(z, ROOT_Z0)?,
		})
	}

	/// Global cell coordinates at the 64 × 64 grid of tiles at `level`.
	#[must_use]
	pub fn cell(self, level: u8) -> (u32, u32) {
		let shift = u32::from(MAX_LEVEL - level);
		(self.x >> shift, self.z >> shift)
	}

	/// Level-6 partition index.
	#[must_use]
	pub fn partition(self) -> u16 {
		let shift = FINE_BITS - u32::from(PARTITION_LEVEL);
		#[expect(
			clippy::cast_possible_truncation,
			reason = "fine cells have 19 bits, so the index has 12"
		)]
		let index = (((self.z >> shift) << PARTITION_LEVEL) | (self.x >> shift)) as u16;
		index
	}
}

/// One system in a leaf, and in the scan's scratch records.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct System {
	pub address: u64,
	pub x: f32,
	pub y: f32,
	pub z: f32,
	/// Whole days from 2014-01-01, or `UNKNOWN_DAY`.
	pub day: u16,
	/// Bit 0 population known, bit 1 population ≥ 1. Bit 2 is only in format 3: nobody's
	/// scan of the system is on file.
	pub flags: u8,
}

impl System {
	#[must_use]
	pub fn fine(&self) -> Option<Fine> {
		Fine::locate(self.x, self.z)
	}

	#[must_use]
	pub fn populated(&self) -> bool {
		self.flags & 2 != 0
	}

	#[must_use]
	pub fn population_known(&self) -> bool {
		self.flags & 1 != 0
	}

	#[must_use]
	pub fn unscanned(&self) -> bool {
		self.flags & v3::UNSCANNED != 0
	}

	/// Row-wise scratch encoding, `LEAF_RECORD_BYTES` long.
	#[must_use]
	pub fn to_bytes(self) -> [u8; LEAF_RECORD_BYTES] {
		let mut out = [0; LEAF_RECORD_BYTES];
		out[..8].copy_from_slice(&self.address.to_le_bytes());
		out[8..12].copy_from_slice(&self.x.to_le_bytes());
		out[12..16].copy_from_slice(&self.y.to_le_bytes());
		out[16..20].copy_from_slice(&self.z.to_le_bytes());
		out[20..22].copy_from_slice(&self.day.to_le_bytes());
		out[22] = self.flags;
		out
	}

	/// Reads a system from its record in a leaf.
	///
	/// # Panics
	/// Panics if `bytes` is shorter than `LEAF_RECORD_BYTES`.
	#[must_use]
	pub fn from_bytes(bytes: &[u8]) -> Self {
		let f = |at: usize| f32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
		Self {
			address: u64::from_le_bytes(bytes[..8].try_into().expect("8 bytes")),
			x: f(8),
			y: f(12),
			z: f(16),
			day: u16::from_le_bytes([bytes[20], bytes[21]]),
			flags: bytes[22],
		}
	}
}

/// One nonempty aggregate cell as stored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
	/// `cz·64 + cx` within the tile.
	pub index: u16,
	pub mean_y: f32,
	pub std_y: f32,
	pub systems: u32,
	pub populated: u32,
	pub ages: [u32; BUCKETS],
}

/// Mergeable cell statistics: counts and a running mean and sum of squared
/// deviations of Y (Chan et al.), so parents can be summed from children.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CellSum {
	systems: u64,
	populated: u64,
	ages: [u64; BUCKETS],
	mean: f64,
	m2: f64,
}

/// Serialized `CellSum` with global cell coordinates, as kept in summaries.
pub const SUMMARY_RECORD_BYTES: usize = 8 + 8 + 8 + 8 * BUCKETS + 8 + 8;

impl CellSum {
	#[must_use]
	pub fn systems(&self) -> u64 {
		self.systems
	}

	#[must_use]
	pub fn populated(&self) -> u64 {
		self.populated
	}

	/// Systems in each age bucket.
	#[must_use]
	pub fn ages(&self) -> &[u64; BUCKETS] {
		&self.ages
	}

	pub fn add(&mut self, y: f32, populated: bool, bucket: usize) {
		self.systems += 1;
		self.populated += u64::from(populated);
		self.ages[bucket] += 1;
		let y = f64::from(y);
		let delta = y - self.mean;
		#[expect(clippy::cast_precision_loss, reason = "counts stay far below 2^52")]
		let n = self.systems as f64;
		self.mean += delta / n;
		self.m2 += delta * (y - self.mean);
	}

	pub fn merge(&mut self, other: &Self) {
		if other.systems == 0 {
			return;
		}
		if self.systems == 0 {
			*self = *other;
			return;
		}
		#[expect(clippy::cast_precision_loss, reason = "counts stay far below 2^52")]
		let (a, b) = (self.systems as f64, other.systems as f64);
		let delta = other.mean - self.mean;
		self.mean += delta * b / (a + b);
		self.m2 += other.m2 + delta * delta * a * b / (a + b);
		self.systems += other.systems;
		self.populated += other.populated;
		for (mine, theirs) in self.ages.iter_mut().zip(other.ages) {
			*mine += theirs;
		}
	}

	/// The stored form of the sums, for the cell with this index.
	///
	/// # Errors
	/// Returns an error if a count exceeds the format's 32-bit cell fields.
	pub fn cell(&self, index: u16) -> Result<Cell> {
		let narrow = |value: u64| u32::try_from(value).context("cell count exceeds u32");
		let mut ages = [0; BUCKETS];
		for (out, value) in ages.iter_mut().zip(self.ages) {
			*out = narrow(value)?;
		}
		#[expect(clippy::cast_precision_loss, reason = "counts stay far below 2^52")]
		let variance = (self.m2 / self.systems as f64).max(0.);
		#[expect(
			clippy::cast_possible_truncation,
			reason = "the format stores f32 summaries"
		)]
		Ok(Cell {
			index,
			mean_y: self.mean as f32,
			std_y: variance.sqrt() as f32,
			systems: narrow(self.systems)?,
			populated: narrow(self.populated)?,
			ages,
		})
	}

	#[must_use]
	pub fn to_bytes(self, gx: u32, gz: u32) -> [u8; SUMMARY_RECORD_BYTES] {
		let mut out = [0; SUMMARY_RECORD_BYTES];
		out[..4].copy_from_slice(&gx.to_le_bytes());
		out[4..8].copy_from_slice(&gz.to_le_bytes());
		out[8..16].copy_from_slice(&self.systems.to_le_bytes());
		out[16..24].copy_from_slice(&self.populated.to_le_bytes());
		for (i, age) in self.ages.iter().enumerate() {
			out[24 + 8 * i..32 + 8 * i].copy_from_slice(&age.to_le_bytes());
		}
		let at = 24 + 8 * BUCKETS;
		out[at..at + 8].copy_from_slice(&self.mean.to_le_bytes());
		out[at + 8..at + 16].copy_from_slice(&self.m2.to_le_bytes());
		out
	}

	/// Reads a cell and its sums from a summary record.
	///
	/// # Panics
	/// Panics if `bytes` is shorter than `SUMMARY_RECORD_BYTES`.
	#[must_use]
	pub fn from_bytes(bytes: &[u8]) -> ((u32, u32), Self) {
		let u = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().expect("8 bytes"));
		let f = |at: usize| f64::from_le_bytes(bytes[at..at + 8].try_into().expect("8 bytes"));
		let mut ages = [0; BUCKETS];
		for (i, age) in ages.iter_mut().enumerate() {
			*age = u(24 + 8 * i);
		}
		let at = 24 + 8 * BUCKETS;
		(
			(
				u32::from_le_bytes(bytes[..4].try_into().expect("4 bytes")),
				u32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes")),
			),
			Self {
				systems: u(8),
				populated: u(16),
				ages,
				mean: f(at),
				m2: f(at + 8),
			},
		)
	}
}

/// Cells keyed by global `(cx, cz)` at one level's cell size.
pub type Summary = BTreeMap<(u32, u32), CellSum>;

/// Halves the resolution of a summary: each output cell merges 2 × 2 inputs.
#[must_use]
pub fn coarsen(summary: &Summary) -> Summary {
	let mut out = Summary::new();
	for (&(x, z), sum) in summary {
		out.entry((x >> 1, z >> 1)).or_default().merge(sum);
	}
	out
}

/// The build's age edges: `midnight − m` calendar months.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgeEdges {
	pub midnight: NaiveDate,
	pub dates: [NaiveDate; BUCKETS - 2],
	/// Day numbers of the edges; a day `d` is older than edge `k` when `d < days[k]`.
	pub days: [i64; BUCKETS - 2],
}

fn epoch() -> NaiveDate {
	NaiveDate::from_ymd_opt(2014, 1, 1).expect("valid epoch")
}

impl AgeEdges {
	/// The days that separate the age buckets, counted back in months from a midnight.
	///
	/// # Errors
	/// Returns an error if an edge falls before the day epoch.
	pub fn new(midnight: NaiveDate) -> Result<Self> {
		let mut dates = [midnight; BUCKETS - 2];
		let mut days = [0; BUCKETS - 2];
		for ((date, day), months) in dates.iter_mut().zip(&mut days).zip(AGE_MONTHS) {
			*date = midnight
				.checked_sub_months(Months::new(months))
				.context("age edge out of range")?;
			*day = (*date - epoch()).num_days();
			ensure!(*day >= 0, "age edge {date} precedes the day epoch");
		}
		Ok(Self {
			midnight,
			dates,
			days,
		})
	}

	/// Bucket 0–12 of a leaf day.
	#[must_use]
	pub fn bucket(&self, day: u16) -> usize {
		if day == UNKNOWN_DAY {
			return UNKNOWN_BUCKET;
		}
		let day = i64::from(day);
		self.days.iter().take_while(|&&edge| day < edge).count()
	}

	/// Edges as RFC 3339 instants for the manifest.
	#[must_use]
	pub fn instants(&self) -> Vec<String> {
		self.dates
			.iter()
			.map(|date| format!("{}T00:00:00Z", date.format("%Y-%m-%d")))
			.collect()
	}
}

/// Day number of a UTC date: whole days from 2014-01-01. Earlier dates clamp to
/// day 0 (older than every edge); dates past the representable range are unknown.
#[must_use]
pub fn day_number(date: NaiveDate) -> u16 {
	u16::try_from((date - epoch()).num_days().max(0))
		.ok()
		.filter(|&day| day != UNKNOWN_DAY)
		.unwrap_or(UNKNOWN_DAY)
}

#[expect(
	clippy::too_many_arguments,
	reason = "one argument per header field, in layout order"
)]
fn header(
	out: &mut Vec<u8>,
	kind: u8,
	id: TileId,
	flags: u8,
	child_mask: u8,
	systems: u64,
	count: usize,
	buckets: u8,
) -> Result<()> {
	ensure!(id.valid(), "tile {id:?} is outside the pyramid");
	out.extend_from_slice(MAGIC);
	out.extend_from_slice(&[kind, id.level, flags, child_mask]);
	out.extend_from_slice(&id.x.to_le_bytes());
	out.extend_from_slice(&id.z.to_le_bytes());
	out.extend_from_slice(&systems.to_le_bytes());
	out.extend_from_slice(&u32::try_from(count)?.to_le_bytes());
	out.extend_from_slice(&[buckets, 0, 0, 0]);
	Ok(())
}

fn validate_leaf(id: TileId, systems: u64, records: &[System], flags: u8) -> Result<()> {
	let n = records.len();
	ensure!(n <= MAX_LEAF_RECORDS, "leaf has {n} records");
	ensure!(
		n > 0 || (id == TileId::ROOT && systems == 0),
		"only an empty root leaf may hold no records"
	);
	ensure!(
		systems >= n as u64,
		"leaf counts fewer systems than records"
	);
	ensure!(
		records.windows(2).all(|w| w[0].address < w[1].address),
		"leaf addresses are not strictly ascending"
	);
	ensure!(
		records.iter().all(|r| r.x.is_finite()
			&& r.y.is_finite()
			&& r.z.is_finite()
			&& r.flags & !flags == 0),
		"leaf record has a non-finite coordinate or reserved flag bits"
	);
	Ok(())
}

/// Uncompressed leaf bytes. `systems` counts every system in the tile; a value
/// above `records.len()` marks the tile truncated.
///
/// # Errors
/// Returns an error if records are not strictly ascending by address, exceed
/// the record limit, carry a non-finite coordinate or reserved flag bits, or
/// if `systems` is below the record count. Only an empty root may have no records.
pub fn encode_leaf(id: TileId, systems: u64, records: &[System]) -> Result<Vec<u8>> {
	encode_leaf_as(id, systems, records, POPULATION_FLAGS)
}

fn encode_leaf_as(id: TileId, systems: u64, records: &[System], flags: u8) -> Result<Vec<u8>> {
	validate_leaf(id, systems, records, flags)?;
	let n = records.len();
	let mut out = Vec::with_capacity(HEADER_BYTES + LEAF_RECORD_BYTES * n);
	header(
		&mut out,
		2,
		id,
		u8::from(systems > n as u64),
		0,
		systems,
		n,
		0,
	)?;
	for r in records {
		out.extend_from_slice(&r.address.to_le_bytes());
	}
	for r in records {
		for value in [r.x, r.y, r.z] {
			out.extend_from_slice(&value.to_le_bytes());
		}
	}
	for r in records {
		out.extend_from_slice(&r.day.to_le_bytes());
	}
	out.extend(records.iter().map(|r| r.flags));
	Ok(out)
}

/// Offset of the first aggregate f32 column: `32 + 2n` rounded up to 4.
#[must_use]
pub fn aligned_aggregate_offset(count: usize) -> usize {
	(HEADER_BYTES + 2 * count + 3) & !3
}

/// Quadrant (child index) of an in-tile cell index.
#[must_use]
pub fn quadrant_of_cell(index: u16) -> u8 {
	let (cx, cz) = (u32::from(index) % GRID, u32::from(index) / GRID);
	u8::from(cz >= GRID / 2) * 2 + u8::from(cx >= GRID / 2)
}

fn validate_aggregate(id: TileId, child_mask: u8, n: usize) -> Result<()> {
	ensure!((1..=GRID_CELLS).contains(&n), "aggregate has {n} cells");
	ensure!((1..=15).contains(&child_mask), "child mask {child_mask}");
	ensure!(id.level < MAX_LEVEL, "aggregate at the maximum level");
	Ok(())
}

fn validate_cell(cell: &Cell, previous: Option<u16>, child_mask: u8) -> Result<()> {
	ensure!(
		usize::from(cell.index) < GRID_CELLS,
		"cell index {}",
		cell.index
	);
	ensure!(
		previous.is_none_or(|index| index < cell.index),
		"cells are not ascending"
	);
	ensure!(cell.systems > 0, "empty cell {}", cell.index);
	ensure!(cell.populated <= cell.systems, "populated exceeds systems");
	ensure!(
		cell.mean_y.is_finite() && cell.std_y.is_finite() && cell.std_y >= 0.,
		"cell {} has a non-finite height summary",
		cell.index
	);
	ensure!(
		cell.ages.iter().map(|&a| u64::from(a)).sum::<u64>() == u64::from(cell.systems),
		"age buckets do not sum to the cell count"
	);
	ensure!(
		child_mask & (1 << quadrant_of_cell(cell.index)) != 0,
		"cell {} lies in a quadrant without a child",
		cell.index
	);
	Ok(())
}

/// Uncompressed aggregate bytes.
///
/// # Errors
/// Returns an error if cells are empty, unordered, inconsistent or in a
/// quadrant outside `child_mask`.
pub fn encode_aggregate(id: TileId, child_mask: u8, cells: &[Cell]) -> Result<Vec<u8>> {
	let n = cells.len();
	validate_aggregate(id, child_mask, n)?;
	let mut systems = 0u64;
	let mut previous = None;
	for cell in cells {
		validate_cell(cell, previous, child_mask)?;
		previous = Some(cell.index);
		systems += u64::from(cell.systems);
	}
	let a = aligned_aggregate_offset(n);
	let mut out = Vec::with_capacity(a + AGGREGATE_RECORD_BYTES * n);
	#[expect(clippy::cast_possible_truncation, reason = "BUCKETS is 13")]
	header(&mut out, 1, id, 0, child_mask, systems, n, BUCKETS as u8)?;
	for cell in cells {
		out.extend_from_slice(&cell.index.to_le_bytes());
	}
	out.resize(a, 0);
	for cell in cells {
		out.extend_from_slice(&cell.mean_y.to_le_bytes());
	}
	for cell in cells {
		out.extend_from_slice(&cell.std_y.to_le_bytes());
	}
	for cell in cells {
		out.extend_from_slice(&cell.systems.to_le_bytes());
	}
	for cell in cells {
		out.extend_from_slice(&cell.populated.to_le_bytes());
	}
	for bucket in 0..BUCKETS {
		for cell in cells {
			out.extend_from_slice(&cell.ages[bucket].to_le_bytes());
		}
	}
	Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
	Aggregate,
	Leaf,
}

impl Kind {
	#[must_use]
	pub fn code(self) -> i16 {
		match self {
			Self::Aggregate => 1,
			Self::Leaf => 2,
		}
	}
}

/// A decoded format-1 tile.
pub type Tile = Decoded<Cell>;

/// All versions have the same leaf layout and different aggregate cell types.
#[derive(Clone, Debug, PartialEq)]
pub enum Decoded<C> {
	Leaf {
		id: TileId,
		systems: u64,
		truncated: bool,
		records: Vec<System>,
	},
	Aggregate {
		id: TileId,
		systems: u64,
		child_mask: u8,
		cells: Vec<C>,
	},
}

impl<C> Decoded<C> {
	#[must_use]
	pub fn id(&self) -> TileId {
		match self {
			Self::Leaf { id, .. } | Self::Aggregate { id, .. } => *id,
		}
	}

	#[must_use]
	pub fn systems(&self) -> u64 {
		match self {
			Self::Leaf { systems, .. } | Self::Aggregate { systems, .. } => *systems,
		}
	}
}

struct Reader<'a> {
	bytes: &'a [u8],
}

impl Reader<'_> {
	fn records(&self, n: usize) -> Vec<System> {
		let base = HEADER_BYTES;
		(0..n)
			.map(|i| System {
				address: self.u64(base + 8 * i),
				x: self.f32(base + 8 * n + 12 * i),
				y: self.f32(base + 8 * n + 12 * i + 4),
				z: self.f32(base + 8 * n + 12 * i + 8),
				day: self.u16(base + 20 * n + 2 * i),
				flags: self.bytes[base + 22 * n + i],
			})
			.collect()
	}

	fn u16(&self, at: usize) -> u16 {
		u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]])
	}
	fn u32(&self, at: usize) -> u32 {
		u32::from_le_bytes(self.bytes[at..at + 4].try_into().expect("4 bytes"))
	}
	fn f32(&self, at: usize) -> f32 {
		f32::from_le_bytes(self.bytes[at..at + 4].try_into().expect("4 bytes"))
	}
	fn u64(&self, at: usize) -> u64 {
		u64::from_le_bytes(self.bytes[at..at + 8].try_into().expect("8 bytes"))
	}
}

/// Decodes and validates uncompressed format-1 bytes, with the same checks as
/// the browser decoder.
///
/// # Errors
/// Returns an error for any malformed input.
pub fn decode(bytes: &[u8]) -> Result<Tile> {
	decode_as(bytes, *MAGIC, POPULATION_FLAGS, 0..=0, |cell, _| Ok(cell))
}

fn decode_as<C>(
	bytes: &[u8],
	magic: [u8; 4],
	leaf_flags: u8,
	extra_per_cell: std::ops::RangeInclusive<usize>,
	read_cell: impl Fn(Cell, &mut &[u8]) -> Result<C>,
) -> Result<Decoded<C>> {
	ensure!(
		(HEADER_BYTES..=MAX_RAW_BYTES).contains(&bytes.len()),
		"invalid tile length"
	);
	ensure!(bytes[..4] == magic, "wrong tile format");
	let r = Reader { bytes };
	let (kind, level, flags, child_mask) = (bytes[4], bytes[5], bytes[6], bytes[7]);
	let id = TileId {
		level,
		x: r.u32(8),
		z: r.u32(12),
	};
	let systems = r.u64(16);
	let n = usize::try_from(r.u32(24))?;
	let buckets = bytes[28];
	ensure!(id.valid(), "tile {id:?} is outside the pyramid");
	ensure!(flags & !1 == 0, "tile flags set reserved bits");
	ensure!(
		bytes[29..32] == [0, 0, 0],
		"header reserved bytes are not zero"
	);
	match kind {
		2 => {
			ensure!(
				child_mask == 0 && buckets == 0,
				"leaf has a child mask or buckets"
			);
			ensure!(n <= MAX_LEAF_RECORDS, "leaf has {n} records");
			ensure!(
				bytes.len() == HEADER_BYTES + LEAF_RECORD_BYTES * n,
				"leaf length"
			);
			let truncated = flags & 1 != 0;
			ensure!(
				if truncated {
					systems > n as u64
				} else {
					systems == n as u64
				},
				"leaf system count disagrees with its records"
			);
			let records = r.records(n);
			validate_leaf(id, systems, &records, leaf_flags)?;
			Ok(Decoded::Leaf {
				id,
				systems,
				truncated,
				records,
			})
		}
		1 => {
			ensure!(flags == 0, "aggregate is flagged truncated");
			ensure!(usize::from(buckets) == BUCKETS, "aggregate buckets");
			validate_aggregate(id, child_mask, n)?;
			let a = aligned_aggregate_offset(n);
			let end = a + AGGREGATE_RECORD_BYTES * n;
			ensure!(
				(end + extra_per_cell.start() * n..=end + extra_per_cell.end() * n)
					.contains(&bytes.len()),
				"aggregate length"
			);
			ensure!(
				bytes[HEADER_BYTES + 2 * n..a].iter().all(|&b| b == 0),
				"aggregate padding is not zero"
			);
			let mut extra = &bytes[end..];
			let mut previous = None;
			let mut total = 0u64;
			let mut cells = Vec::with_capacity(n);
			for i in 0..n {
				let cell = Cell {
					index: r.u16(HEADER_BYTES + 2 * i),
					mean_y: r.f32(a + 4 * i),
					std_y: r.f32(a + 4 * n + 4 * i),
					systems: r.u32(a + 8 * n + 4 * i),
					populated: r.u32(a + 12 * n + 4 * i),
					ages: std::array::from_fn(|b| r.u32(a + 16 * n + 4 * (b * n + i))),
				};
				validate_cell(&cell, previous, child_mask)?;
				previous = Some(cell.index);
				total += u64::from(cell.systems);
				cells.push(read_cell(cell, &mut extra)?);
			}
			ensure!(extra.is_empty(), "trailing aggregate bytes");
			ensure!(
				total == systems,
				"aggregate header disagrees with its cells"
			);
			Ok(Decoded::Aggregate {
				id,
				systems,
				child_mask,
				cells,
			})
		}
		other => bail!("tile kind {other} is not 1 or 2"),
	}
}

/// Gzip a raw tile into its stored payload.
///
/// # Errors
/// Returns an error if compression fails.
pub fn compress(raw: &[u8]) -> Result<Vec<u8>> {
	let mut encoder = GzEncoder::new(Vec::with_capacity(raw.len() / 2), Compression::new(6));
	encoder.write_all(raw)?;
	Ok(encoder.finish()?)
}

/// Inflate a stored payload, bounded by the largest valid tile.
///
/// # Errors
/// Returns an error for invalid gzip or an oversized tile.
pub fn decompress(payload: &[u8]) -> Result<Vec<u8>> {
	ensure!(
		payload.len() <= MAX_PAYLOAD_BYTES,
		"compressed tile is too large"
	);
	let mut raw = Vec::new();
	let mut decoder = GzDecoder::new(payload);
	decoder
		.by_ref()
		.take(MAX_RAW_BYTES as u64 + 1)
		.read_to_end(&mut raw)?;
	ensure!(raw.len() <= MAX_RAW_BYTES, "tile payload is too large");
	ensure!(decoder.into_inner().is_empty(), "trailing gzip data");
	Ok(raw)
}

/// A tile ready to store.
#[derive(Clone, Debug)]
pub struct Encoded {
	pub id: TileId,
	pub kind: Kind,
	pub systems: u64,
	/// Gzip payload.
	pub payload: Vec<u8>,
}

/// Encodes an aggregate from a summary at `id`'s cell size.
///
/// # Errors
/// Returns an error if a summary cell lies outside `id` or encoding fails.
pub fn aggregate_tile(id: TileId, summary: &Summary, child_mask: u8) -> Result<Encoded> {
	let mut cells = Vec::with_capacity(summary.len());
	let mut systems = 0;
	for (&(gx, gz), sum) in summary {
		ensure!(
			gx >> 6 == id.x && gz >> 6 == id.z,
			"cell outside tile {id:?}"
		);
		let index = u16::try_from((gz & 63) * GRID + (gx & 63))?;
		cells.push(sum.cell(index)?);
		systems += sum.systems;
	}
	cells.sort_unstable_by_key(|cell| cell.index);
	Ok(Encoded {
		id,
		kind: Kind::Aggregate,
		systems,
		payload: compress(&encode_aggregate(id, child_mask, &cells)?)?,
	})
}

/// Encodes a leaf. `systems` must be sorted by ascending unique address;
/// at most `MAX_LEAF_RECORDS` of the lowest addresses are kept.
///
/// # Errors
/// Returns an error if encoding fails.
pub fn leaf_tile(id: TileId, systems: &[System]) -> Result<Encoded> {
	let kept = &systems[..systems.len().min(MAX_LEAF_RECORDS)];
	Ok(Encoded {
		id,
		kind: Kind::Leaf,
		systems: systems.len() as u64,
		payload: compress(&encode_leaf(id, systems.len() as u64, kept)?)?,
	})
}

/// Builds tiles from systems. Leaf and aggregate decisions follow the design:
/// a node with at most `leaf_cap` systems, or at `max_level`, is a leaf.
#[derive(Clone, Debug)]
pub struct Pyramid {
	pub edges: AgeEdges,
	pub leaf_cap: usize,
	pub max_level: u8,
}

impl Pyramid {
	#[must_use]
	pub fn new(edges: AgeEdges) -> Self {
		Self {
			edges,
			leaf_cap: LEAF_CAP,
			max_level: MAX_LEVEL,
		}
	}

	/// Cell summary of systems at the cell size of tiles at `level`.
	#[must_use]
	pub fn summarize(&self, systems: &[System], level: u8) -> Summary {
		let mut out = Summary::new();
		for system in systems {
			let Some(fine) = system.fine() else { continue };
			out.entry(fine.cell(level)).or_default().add(
				system.y,
				system.populated(),
				self.edges.bucket(system.day),
			);
		}
		out
	}

	/// Encodes `id` and every descendant over `systems`, which must lie inside
	/// `id` and be sorted by ascending unique address.
	///
	/// # Errors
	/// Returns an error if encoding or `emit` fails.
	pub fn subtree(
		&self,
		id: TileId,
		systems: &[System],
		emit: &mut dyn FnMut(Encoded) -> Result<()>,
	) -> Result<()> {
		self.subtree_with(id, systems, emit, &|id, rows, mask| match mask {
			None => leaf_tile(id, rows),
			Some(mask) => aggregate_tile(id, &self.summarize(rows, id.level), mask),
		})
	}

	fn subtree_with(
		&self,
		id: TileId,
		systems: &[System],
		emit: &mut dyn FnMut(Encoded) -> Result<()>,
		encode: &impl Fn(TileId, &[System], Option<u8>) -> Result<Encoded>,
	) -> Result<()> {
		if systems.is_empty() {
			return Ok(());
		}
		if systems.len() <= self.leaf_cap || id.level >= self.max_level {
			return emit(encode(id, systems, None)?);
		}
		let mut children: [Vec<System>; 4] = Default::default();
		for system in systems {
			let fine = system.fine().context("system outside the root square")?;
			let child = TileId::of_fine(id.level + 1, fine);
			let i = (child.z & 1) * 2 + (child.x & 1);
			children[i as usize].push(*system);
		}
		let mask = children
			.iter()
			.enumerate()
			.filter(|(_, c)| !c.is_empty())
			.fold(0u8, |mask, (i, _)| mask | (1 << i));
		emit(encode(id, systems, Some(mask))?)?;
		for (i, child) in (0u8..).zip(&children) {
			self.subtree_with(id.child(i), child, emit, encode)?;
		}
		Ok(())
	}
}

/// The `manifest` column of a generation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
	pub root: Root,
	pub grid: u32,
	pub max_level: u8,
	pub leaf_cap: u32,
	pub day_epoch: String,
	pub age_months: Vec<u32>,
	pub age_edges: Vec<String>,
	/// Placed systems after duplicate removal, decimal.
	pub systems: String,
	/// System rows read outside the root square, decimal.
	pub outside: String,
	/// Always 0: every stored system has coordinates.
	pub without_coordinates: String,
	pub y: YRange,
	pub tiles: TileCounts,
	pub payload_bytes: String,
	pub scan: ScanStats,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Root {
	pub x0: i64,
	pub z0: i64,
	pub edge_ly: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct YRange {
	pub min: f64,
	pub max: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileCounts {
	pub aggregate: u64,
	pub leaf: u64,
}

/// What the scan read, for operators. Counts are decimal strings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanStats {
	/// System rows read, including duplicates and unplaced rows.
	pub rows: String,
	/// Rows read twice and removed by address.
	pub duplicates: String,
	/// Rows whose address is negative.
	pub invalid_keys: String,
	/// Heap blocks walked.
	pub blocks: String,
}

impl Manifest {
	/// The constant part of a manifest for a build with these edges.
	#[must_use]
	pub fn new(edges: &AgeEdges) -> Self {
		#[expect(clippy::cast_possible_truncation, reason = "exact constants")]
		Self {
			root: Root {
				x0: ROOT_X0 as i64,
				z0: ROOT_Z0 as i64,
				edge_ly: ROOT_EDGE as i64,
			},
			grid: GRID,
			max_level: MAX_LEVEL,
			leaf_cap: LEAF_CAP as u32,
			day_epoch: DAY_EPOCH.into(),
			age_months: AGE_MONTHS.to_vec(),
			age_edges: edges.instants(),
			systems: "0".into(),
			outside: "0".into(),
			without_coordinates: "0".into(),
			y: YRange { min: 0., max: 0. },
			tiles: TileCounts::default(),
			payload_bytes: "0".into(),
			scan: ScanStats::default(),
		}
	}
}

#[cfg(test)]
#[path = "explorer_tests.rs"]
mod tests;
