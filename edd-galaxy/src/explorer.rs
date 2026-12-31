//! The tiles of the galaxy map: their geometry, their three formats, and how to build
//! them.
//!
//! The dashboard draws a map with all systems whose position is known. It can't load them
//! all, so they are stored in *tiles*. A tile is a square of the map as seen from above,
//! with its systems or a summary of them. `edd-galaxy-sync` builds the tiles from the
//! database, and the browser decodes them. This module is what both must agree on. It
//! uses no database.
//! `docs/design/GALAXY-EXPLORER.md` describes the bytes.
//!
//! # How the map is divided
//!
//! - The *root* tile covers the whole map: [`ROOT_EDGE`] light-years in X and in Z. The
//!   height Y does not divide anything.
//! - Each tile can have four *children*, the quarters of its square. The root has *level*
//!   0, and its children have level 1. [`MAX_LEVEL`] is the deepest. A [`TileId`] names a
//!   tile.
//! - A tile with few systems is a *leaf*. It has a record of each system.
//! - Any other tile is an *aggregate*. It has a grid of 64 × 64 *cells*, with counts for
//!   each cell that is not empty. The systems themselves are further down.
//! - A *fine cell* is a cell of the deepest level, 0.25 light-years wide. See [`Fine`].
//!
//! A *generation* is a complete set of tiles from one build. Its tiles have the same
//! format, and one manifest describes them.
//!
//! # Formats
//!
//! | Format | Module | What it has |
//! |---|---|---|
//! | 1 | this one | Counts of systems, populated ones and ages, with the mean height |
//! | 2 | [`v2`] | Also how the systems of a cell are spread over the height |
//! | 3 | [`v3`] | Also which systems nobody has shared a scan of |
//!
//! New tiles should have format 3. The others are here because stored generations can
//! still have them. Leaves are nearly the same in all formats, but each format has its
//! own functions to encode and decode. **Those in this module, such as [`decode`],
//! [`leaf_tile`] and [`coarsen`], are for format 1.** New code uses the ones of [`v3`].
//!
//! # Build and read tiles
//!
//! [`Pyramid`] turns a list of systems into a tile and everything below it. If there are
//! too many systems for one list, build the tiles of each *partition* on its own. That is
//! a tile of [`PARTITION_LEVEL`]. Then make the aggregates of the lower levels from
//! summaries, with [`v3::coarsen`] and [`v3::aggregate_tile`].
//!
//! ```
//! use chrono::NaiveDate;
//! use edd_galaxy::explorer::{
//!     AgeEdges, Kind, Pyramid, System, TileId, day_number, decompress,
//!     v3::{self, UNSCANNED},
//! };
//!
//! let midnight = NaiveDate::from_ymd_opt(2026, 1, 31).ok_or("no such day")?;
//! let pyramid = Pyramid::new(AgeEdges::new(midnight)?);
//! let systems = [System {
//!     address: 42,
//!     x: 1.5,
//!     y: -20.0,
//!     z: 300.0,
//!     day: day_number(midnight),
//!     flags: UNSCANNED,
//! }];
//!
//! let mut tiles = Vec::new();
//! pyramid.subtree_v3(TileId::ROOT, &systems, &mut |tile| {
//!     tiles.push(tile);
//!     Ok(())
//! })?;
//!
//! // So few systems fit into one leaf.
//! assert_eq!(tiles.len(), 1);
//! assert_eq!(tiles[0].kind, Kind::Leaf);
//! let tile = v3::decode(&decompress(&tiles[0].payload)?)?;
//! assert_eq!(tile.systems(), 1);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
use anyhow::{Context, Result, bail, ensure};
use chrono::{Months, NaiveDate};
use flate2::{Compression, bufread::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};

pub mod v2;
pub mod v3;

/// The number of this format.
pub const FORMAT: i16 = 1;
/// The length of the header at the start of a tile, in bytes.
pub const HEADER_BYTES: usize = 32;
/// How many cells an aggregate has along each side.
pub const GRID: u32 = 64;
/// How many cells an aggregate can have in all.
pub const GRID_CELLS: usize = 4096;
/// How many age buckets a cell has. See [`AgeEdges`].
pub const BUCKETS: usize = 13;
/// The age bucket of systems whose [`System::day`] is not known.
pub const UNKNOWN_BUCKET: usize = 12;
/// The value of [`System::day`] if it is not known.
pub const UNKNOWN_DAY: u16 = u16::MAX;
/// The deepest level, where a cell is 0.25 light-years wide.
pub const MAX_LEVEL: u8 = 13;
/// The most systems of a leaf at a level lower than [`MAX_LEVEL`].
///
/// A tile with more has children.
pub const LEAF_CAP: usize = 4096;
/// The most records that the format allows in a leaf.
///
/// A leaf at [`MAX_LEVEL`] with more systems counts them all, but keeps only the lowest
/// addresses.
pub const MAX_LEAF_RECORDS: usize = 262_144;
/// The bytes that a leaf needs for each system.
pub const LEAF_RECORD_BYTES: usize = 23;
/// The bytes that an aggregate of format 1 needs for each cell, without its index.
pub const AGGREGATE_RECORD_BYTES: usize = 16 + 4 * BUCKETS;
/// The west edge of the root tile: its lowest X, in light-years.
pub const ROOT_X0: f64 = -65_536.;
/// The south edge of the root tile: its lowest Z, in light-years.
pub const ROOT_Z0: f64 = -32_768.;
/// The length of each side of the root tile, in light-years.
pub const ROOT_EDGE: f64 = 131_072.;
/// The ages in months that separate the age buckets. See [`AgeEdges`].
pub const AGE_MONTHS: [u32; BUCKETS - 2] = [1, 2, 3, 4, 6, 9, 12, 18, 24, 36, 60];
/// Day 0 of [`System::day`].
pub const DAY_EPOCH: &str = "2014-01-01T00:00:00Z";
/// How many bits a coordinate of a [`Fine`] cell has.
///
/// The root tile is 2^19 fine cells wide.
pub const FINE_BITS: u32 = 19;
/// The level of the tiles into which a build divides the systems.
///
/// Such a tile is 2,048 light-years wide.
pub const PARTITION_LEVEL: u8 = 6;
/// How many tiles the [`PARTITION_LEVEL`] has.
pub const PARTITIONS: usize = 1 << (2 * PARTITION_LEVEL);
/// The length of the largest tile before compression: a leaf with [`MAX_LEAF_RECORDS`].
pub const MAX_RAW_BYTES: usize = HEADER_BYTES + LEAF_RECORD_BYTES * MAX_LEAF_RECORDS;
/// The most bytes of a compressed tile that [`decompress`] accepts.
///
/// It leaves room for data that compression makes a little longer.
pub const MAX_PAYLOAD_BYTES: usize = MAX_RAW_BYTES + 65_536;
const MAGIC: &[u8; 4] = b"EGT1";
/// The leaf flags of formats 1 and 2.
const POPULATION_FLAGS: u8 = 3;

/// Names a tile by its level and its place in that level.
///
/// [`ROOT`](Self::ROOT) is the whole map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TileId {
	/// From 0 for the root to [`MAX_LEVEL`].
	pub level: u8,
	/// The column, counted from the west edge.
	pub x: u32,
	/// The row, counted from the south edge.
	pub z: u32,
}

impl TileId {
	/// The tile that covers the whole map.
	pub const ROOT: Self = Self {
		level: 0,
		x: 0,
		z: 0,
	};

	/// One of the four children. `i` is 0 to 3: add 1 for the east half and 2 for the
	/// north half.
	///
	/// It does not check that the tile can have children. One at [`MAX_LEVEL`] has none.
	#[must_use]
	pub fn child(self, i: u8) -> Self {
		Self {
			level: self.level + 1,
			x: 2 * self.x + u32::from(i & 1),
			z: 2 * self.z + u32::from(i >> 1),
		}
	}

	/// The tile at `level` that a fine cell lies in.
	///
	/// `level` must be at most [`MAX_LEVEL`].
	#[must_use]
	pub fn of_fine(level: u8, fine: Fine) -> Self {
		let shift = FINE_BITS - u32::from(level);
		Self {
			level,
			x: fine.x >> shift,
			z: fine.z >> shift,
		}
	}

	/// The number of the partition that the tile lies in.
	///
	/// It is `None` for a level lower than [`PARTITION_LEVEL`], where a tile is larger than
	/// a partition.
	#[must_use]
	pub fn partition(self) -> Option<u16> {
		let shift = self.level.checked_sub(PARTITION_LEVEL)?;
		u16::try_from(((self.z >> shift) << PARTITION_LEVEL) | (self.x >> shift)).ok()
	}

	/// The tile that a partition covers.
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

/// The place of a cell of the deepest level, counted over the whole map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fine {
	/// The column, counted from the west edge.
	pub x: u32,
	/// The row, counted from the south edge.
	pub z: u32,
}

impl Fine {
	/// The fine cell at X and Z in light-years, or `None` outside the root tile.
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

	/// The cell that this one lies in, for tiles at `level`, counted over the whole map.
	///
	/// `level` must be at most [`MAX_LEVEL`].
	#[must_use]
	pub fn cell(self, level: u8) -> (u32, u32) {
		let shift = u32::from(MAX_LEVEL - level);
		(self.x >> shift, self.z >> shift)
	}

	/// The number of the partition that the cell lies in.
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

/// A system in a leaf. The builder also keeps such records in its working files.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct System {
	/// The game's number of the system.
	pub address: u64,
	/// The X coordinate in light-years, from west to east.
	pub x: f32,
	/// The Y coordinate in light-years, the height above the middle plane of the galaxy.
	pub y: f32,
	/// The Z coordinate in light-years, from south to north.
	pub z: f32,
	/// The day of the newest report about the system, or [`UNKNOWN_DAY`].
	///
	/// It is the number of whole days in UTC since [`DAY_EPOCH`]. [`day_number`] computes
	/// it.
	pub day: u16,
	/// What else is known, as bits.
	///
	/// Add 1 if the population is known, 2 if somebody lives there, and in format 3
	/// [`v3::UNSCANNED`] if nobody's scan of the system is on file.
	pub flags: u8,
}

impl System {
	/// The fine cell of the system, or `None` if it is outside the root tile.
	#[must_use]
	pub fn fine(&self) -> Option<Fine> {
		Fine::locate(self.x, self.z)
	}

	/// Whether somebody is known to live there.
	///
	/// It is also false if the population is not known. See
	/// [`population_known`](Self::population_known).
	#[must_use]
	pub fn populated(&self) -> bool {
		self.flags & 2 != 0
	}

	/// Whether the population is known, which can be none.
	#[must_use]
	pub fn population_known(&self) -> bool {
		self.flags & 1 != 0
	}

	/// Whether nobody's scan of the system is on file.
	///
	/// Formats 1 and 2 can't store this, so it means something only for a system of
	/// format 3.
	#[must_use]
	pub fn unscanned(&self) -> bool {
		self.flags & v3::UNSCANNED != 0
	}

	/// The record of the system in the working files of a build, `LEAF_RECORD_BYTES`
	/// long.
	///
	/// A leaf has the same fields in another order.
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

	/// Reads a system from a record of [`to_bytes`](Self::to_bytes).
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

/// A cell of an aggregate of format 1, as stored. Empty cells are not stored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
	/// The place in the tile: 64 times the row, counted from the south, plus the column.
	pub index: u16,
	/// The mean height Y of the systems, in light-years.
	pub mean_y: f32,
	/// The standard deviation of the height, in light-years.
	pub std_y: f32,
	/// How many systems the cell has.
	pub systems: u32,
	/// In how many of them somebody is known to live.
	pub populated: u32,
	/// How many systems each age bucket has. See [`AgeEdges`].
	pub ages: [u32; BUCKETS],
}

/// The counts of a cell while a build adds systems to it.
///
/// [`Default`] is an empty cell. The sums of four cells can be merged into the one of the
/// larger cell around them, without another look at the systems.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CellSum {
	systems: u64,
	populated: u64,
	ages: [u64; BUCKETS],
	mean: f64,
	m2: f64,
}

/// The length of a record of [`CellSum::to_bytes`].
pub const SUMMARY_RECORD_BYTES: usize = 8 + 8 + 8 + 8 * BUCKETS + 8 + 8;

impl CellSum {
	/// How many systems were added.
	#[must_use]
	pub fn systems(&self) -> u64 {
		self.systems
	}

	/// How many of them were populated.
	#[must_use]
	pub fn populated(&self) -> u64 {
		self.populated
	}

	/// How many of them each age bucket has.
	#[must_use]
	pub fn ages(&self) -> &[u64; BUCKETS] {
		&self.ages
	}

	/// Adds a system at height `y` whose age is in `bucket`. See [`AgeEdges::bucket`].
	///
	/// # Panics
	/// Panics if `bucket` is not below [`BUCKETS`].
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

	/// Adds the systems of another part of the cell.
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
	/// The cell must have a system. The height of an empty one is no number, and no tile
	/// accepts it.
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

	/// A record of the sums for the working files of a build.
	///
	/// `gx` and `gz` are the cell's key in a [`Summary`].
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

	/// Reads the key of a cell and its sums from a record of
	/// [`to_bytes`](Self::to_bytes).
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

/// The cells of tiles at one level, by column and row counted over the whole map.
pub type Summary = BTreeMap<(u32, u32), CellSum>;

/// Turns the cells of one level into those of the level above.
///
/// Each cell of the result merges 2 × 2 of the input.
#[must_use]
pub fn coarsen(summary: &Summary) -> Summary {
	let mut out = Summary::new();
	for (&(x, z), sum) in summary {
		out.entry((x >> 1, z >> 1)).or_default().merge(sum);
	}
	out
}

/// The days that separate the *age buckets* of a build.
///
/// A cell counts its systems by the age of their newest report. Bucket 0 has those of the
/// last month, bucket 1 those of the month before, and so on with the ages of
/// [`AGE_MONTHS`]. Bucket 11 has all that are older, and [`UNKNOWN_BUCKET`] those of
/// unknown age.
///
/// A build uses the same days from start to end, however long it takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgeEdges {
	/// The day from which the ages are counted back.
	///
	/// A build takes the UTC date on which it started.
	pub midnight: NaiveDate,
	/// The first day of each bucket from 0 to 10, the newest first.
	pub dates: [NaiveDate; BUCKETS - 2],
	/// The same days as [`dates`](Self::dates), as numbers that compare with
	/// [`System::day`].
	pub days: [i64; BUCKETS - 2],
}

fn epoch() -> NaiveDate {
	NaiveDate::from_ymd_opt(2014, 1, 1).expect("valid epoch")
}

impl AgeEdges {
	/// Counts the ages back from midnight at the start of a day.
	///
	/// # Errors
	/// Returns an error if a day falls before [`DAY_EPOCH`].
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

	/// The age bucket of a [`System::day`].
	#[must_use]
	pub fn bucket(&self, day: u16) -> usize {
		if day == UNKNOWN_DAY {
			return UNKNOWN_BUCKET;
		}
		let day = i64::from(day);
		self.days.iter().take_while(|&&edge| day < edge).count()
	}

	/// The days as RFC 3339 times, for [`Manifest::age_edges`].
	#[must_use]
	pub fn instants(&self) -> Vec<String> {
		self.dates
			.iter()
			.map(|date| format!("{}T00:00:00Z", date.format("%Y-%m-%d")))
			.collect()
	}
}

/// The number of a UTC day for [`System::day`].
///
/// A day before [`DAY_EPOCH`] counts as day 0. One that is too late for the format gives
/// [`UNKNOWN_DAY`].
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

/// The bytes of a leaf of format 1, before compression.
///
/// `systems` counts every system in the tile. A value above `records.len()` marks the
/// tile truncated.
///
/// # Errors
/// Returns an error if records are not strictly ascending by address, exceed the record
/// limit, carry a non-finite coordinate or reserved flag bits, or if `systems` is below
/// the record count. Only an empty root may have no records.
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

/// Where the heights begin in an aggregate with `count` cells, in bytes from its start.
///
/// The indexes of the cells are before them, and a gap that makes the offset a multiple
/// of 4.
#[must_use]
pub fn aligned_aggregate_offset(count: usize) -> usize {
	(HEADER_BYTES + 2 * count + 3) & !3
}

/// The child that has the systems of a cell, from the cell's [`index`](Cell::index).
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

/// The bytes of an aggregate of format 1, before compression.
///
/// Bit `i` of `child_mask` says that the tile has child `i`. See [`TileId::child`]. The
/// cells are sorted by their index.
///
/// # Errors
/// Returns an error if cells are empty, unordered, inconsistent or in a quadrant outside
/// `child_mask`.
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

/// Whether a tile has systems or counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
	/// The tile has counts for each cell.
	Aggregate,
	/// The tile has a record of each system.
	Leaf,
}

impl Kind {
	/// The number in the tile's header and in the database.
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

/// A decoded tile of any format. `C` is the format's own type for a cell.
#[derive(Clone, Debug, PartialEq)]
pub enum Decoded<C> {
	/// A tile with its systems.
	Leaf {
		/// Which tile it is.
		id: TileId,
		/// How many systems the tile has, also those without a record.
		systems: u64,
		/// Whether some systems have no record, because there were more than
		/// [`MAX_LEAF_RECORDS`].
		truncated: bool,
		/// The systems by ascending address.
		records: Vec<System>,
	},
	/// A tile with counts.
	Aggregate {
		/// Which tile it is.
		id: TileId,
		/// How many systems the tile has.
		systems: u64,
		/// Which children exist: bit `i` is set for child `i`. See [`TileId::child`].
		child_mask: u8,
		/// The cells that are not empty, by ascending index.
		cells: Vec<C>,
	},
}

impl<C> Decoded<C> {
	/// Which tile it is.
	#[must_use]
	pub fn id(&self) -> TileId {
		match self {
			Self::Leaf { id, .. } | Self::Aggregate { id, .. } => *id,
		}
	}

	/// How many systems the tile has, also those that a truncated leaf left out.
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

/// Reads and checks a tile of format 1, after [`decompress`].
///
/// It makes the same checks as the decoder in the browser.
///
/// # Errors
/// Returns an error for any malformed input, and for a tile of another format.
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

/// Compresses the bytes of a tile with gzip, as the database stores them.
///
/// # Errors
/// Returns an error if compression fails.
pub fn compress(raw: &[u8]) -> Result<Vec<u8>> {
	let mut encoder = GzEncoder::new(Vec::with_capacity(raw.len() / 2), Compression::new(6));
	encoder.write_all(raw)?;
	Ok(encoder.finish()?)
}

/// Undoes [`compress`]. It stops at the length of the largest valid tile.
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

/// A tile that is ready to store.
#[derive(Clone, Debug)]
pub struct Encoded {
	/// Which tile it is.
	pub id: TileId,
	/// Whether it is a leaf.
	pub kind: Kind,
	/// How many systems it has, also those that a truncated leaf left out.
	pub systems: u64,
	/// The compressed bytes of the tile.
	pub payload: Vec<u8>,
}

/// Makes an aggregate of format 1 from a summary.
///
/// The summary must have the cells of `id` and no others. [`encode_aggregate`] explains
/// `child_mask`.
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

/// Makes a leaf of format 1.
///
/// `systems` must be sorted by ascending unique address. At most [`MAX_LEAF_RECORDS`] of
/// the lowest addresses are kept.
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

/// Builds a tile and all tiles below it from a list of systems.
///
/// A tile with at most `leaf_cap` systems, or at `max_level`, becomes a leaf. Any other
/// one becomes an aggregate, and its children are built too.
#[derive(Clone, Debug)]
pub struct Pyramid {
	/// The days that separate the age buckets.
	pub edges: AgeEdges,
	/// The most systems of a leaf at a level lower than [`max_level`](Self::max_level).
	pub leaf_cap: usize,
	/// The level at which a tile is a leaf in any case, at most [`MAX_LEVEL`].
	pub max_level: u8,
}

impl Pyramid {
	/// Uses [`LEAF_CAP`] and [`MAX_LEVEL`].
	#[must_use]
	pub fn new(edges: AgeEdges) -> Self {
		Self {
			edges,
			leaf_cap: LEAF_CAP,
			max_level: MAX_LEVEL,
		}
	}

	/// Counts systems in the cells of tiles at `level`, for format 1.
	///
	/// It leaves out systems outside the root tile. `level` must be at most
	/// [`MAX_LEVEL`].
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

	/// Builds the tile `id` and all tiles below it in format 1, and passes each to
	/// `emit`.
	///
	/// `systems` must lie inside `id` and be sorted by ascending unique address. A tile
	/// comes before its children. Without systems there are no tiles.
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

/// Describes a generation of format 1 to its readers.
///
/// The database stores it as JSON with the generation. [`new`](Self::new) fills in what
/// is the same for each build, and the builder adds what it counted. Large counts are
/// decimal text, because not every reader of JSON can keep them exact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
	/// Where the root tile is.
	pub root: Root,
	/// How many cells an aggregate has along each side.
	pub grid: u32,
	/// The deepest level that a tile can have.
	pub max_level: u8,
	/// The most systems of a leaf at any level but the deepest.
	pub leaf_cap: u32,
	/// Day 0 of [`System::day`].
	pub day_epoch: String,
	/// The ages in months that separate the age buckets.
	pub age_months: Vec<u32>,
	/// The days that separate the age buckets as RFC 3339 times, the newest first.
	pub age_edges: Vec<String>,
	/// How many systems the tiles have, as decimal text.
	pub systems: String,
	/// How many systems were left out because they are outside the root tile, as decimal
	/// text.
	pub outside: String,
	/// How many systems were left out because their position is not known, as decimal
	/// text.
	pub without_coordinates: String,
	/// The lowest and the highest system.
	pub y: YRange,
	/// How many tiles there are.
	pub tiles: TileCounts,
	/// How many bytes the compressed tiles take, as decimal text.
	pub payload_bytes: String,
	/// What the build read from the database.
	pub scan: ScanStats,
}

/// Where the root tile is, in light-years.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Root {
	/// The west edge: the lowest X.
	pub x0: i64,
	/// The south edge: the lowest Z.
	pub z0: i64,
	/// The length of each side.
	pub edge_ly: i64,
}

/// The heights between which the systems of a generation are, in light-years.
///
/// Both are 0 if there are no systems.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct YRange {
	/// The lowest Y.
	pub min: f64,
	/// The highest Y.
	pub max: f64,
}

/// How many tiles of each kind a generation has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileCounts {
	/// Tiles with counts.
	pub aggregate: u64,
	/// Tiles with systems.
	pub leaf: u64,
}

/// What the build read from the database, for operators. Counts are decimal text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanStats {
	/// System rows read, including duplicates and unplaced rows.
	pub rows: String,
	/// Rows read twice and removed by address.
	pub duplicates: String,
	/// Rows whose address is negative.
	pub invalid_keys: String,
	/// The PostgreSQL pages of the table of systems that were read.
	pub blocks: String,
}

impl Manifest {
	/// A manifest for a build with these edges, with all counts still at zero.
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
