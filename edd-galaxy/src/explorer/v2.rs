//! Format 2 of the map tiles: it adds a *height profile* to each cell of an aggregate.
//!
//! A height profile counts the systems of a cell in [`BANDS`] ranges of the height Y.
//! With it the map can leave out what is too high or too low, also from far away.
//!
//! The other columns and the leaves are as in format 1. All tiles of a generation must
//! have the same format, so encode its leaves with this module too. The names here mean
//! the same as those of the [parent module](super).
use super::{
	AgeEdges, Encoded, GRID, GRID_CELLS, Kind, MAX_LEAF_RECORDS, MAX_LEVEL, Pyramid, System,
	TileId, compress,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

/// The number of this format.
pub const FORMAT: i16 = 2;
const MAGIC: &[u8; 4] = b"EGT2";
/// The heights that separate the bands, in light-years.
///
/// A height that equals an edge is in the band above it. The first and the last band have
/// no end.
pub const HEIGHT_EDGES_LY: [i16; 23] = [
	-4096, -2048, -1536, -1024, -896, -768, -640, -512, -384, -256, -128, 0, 128, 256, 384, 512,
	640, 768, 896, 1024, 1536, 2048, 4096,
];
/// How many bands a height profile has.
pub const BANDS: usize = HEIGHT_EDGES_LY.len() + 1;
/// A height profile: how many systems each band has, the lowest band first.
pub type Heights = [u32; BANDS];
// Each extra run needs at least one intervening zero, saving four count
// bytes at a cost of two run header bytes. One full run is the largest.
pub(super) const MAX_PROFILE_BYTES: usize = 3 + 4 * BANDS;
/// No aggregate of this format is longer than this, before compression.
pub const MAX_AGGREGATE_BYTES: usize =
	super::HEADER_BYTES + GRID_CELLS * (2 + super::AGGREGATE_RECORD_BYTES + MAX_PROFILE_BYTES);

/// Describes a generation of format 2 to its readers.
///
/// It is the manifest of format 1 with [`HEIGHT_EDGES_LY`] added. One with other edges
/// can't be read.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
	/// What format 1 has too.
	#[serde(flatten, deserialize_with = "read_base")]
	pub base: super::Manifest,
	#[serde(deserialize_with = "read_edges")]
	height_edges_ly: [i16; BANDS - 1],
}

// With serde_json's arbitrary_precision feature, Serde buffers flattened
// decimal fields as maps. Let Value restore the numbers before reading YRange.
fn read_base<'de, D: Deserializer<'de>>(d: D) -> Result<super::Manifest, D::Error> {
	serde_json::from_value(serde_json::Value::deserialize(d)?).map_err(serde::de::Error::custom)
}

fn read_edges<'de, D: Deserializer<'de>>(d: D) -> Result<[i16; BANDS - 1], D::Error> {
	let edges = <[i16; BANDS - 1]>::deserialize(d)?;
	if edges != HEIGHT_EDGES_LY {
		return Err(serde::de::Error::custom("unexpected format-2 height edges"));
	}
	Ok(edges)
}

impl Manifest {
	/// A manifest for a build with these edges, with all counts still at zero.
	#[must_use]
	pub fn new(edges: &AgeEdges) -> Self {
		Self {
			base: super::Manifest::new(edges),
			height_edges_ly: HEIGHT_EDGES_LY,
		}
	}
}

/// A cell of an aggregate of format 2.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
	/// What format 1 has too.
	pub base: super::Cell,
	/// The height profile. Its counts add up to the systems of the cell.
	pub heights: Heights,
}

/// A decoded tile of format 2.
pub type Tile = super::Decoded<Cell>;

/// The band that a height in light-years lies in, or `None` if it is not finite.
#[must_use]
pub fn band(y: f32) -> Option<usize> {
	y.is_finite()
		.then(|| HEIGHT_EDGES_LY.partition_point(|&edge| f32::from(edge) <= y))
}

pub(super) fn check_total(heights: &Heights, systems: u32) -> Result<()> {
	ensure!(
		heights.iter().copied().map(u64::from).sum::<u64>() == u64::from(systems),
		"height counts do not sum to cell systems"
	);
	Ok(())
}

/// The counts of a cell while a build adds systems to it.
///
/// Its functions check the counts, so that the cell always fits the format.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CellSum {
	base: super::CellSum,
	heights: Heights,
}

impl CellSum {
	/// The parts of the sums, for a program that saves them in its working files.
	#[must_use]
	pub fn parts(&self) -> (&super::CellSum, &Heights) {
		(&self.base, &self.heights)
	}

	/// Puts the sums together again from [`parts`](Self::parts).
	///
	/// # Errors
	/// Returns an error if the parts are empty, damaged or do not fit each other.
	pub fn from_parts(base: super::CellSum, heights: Heights) -> Result<Self> {
		ensure!(
			base.m2.is_finite() && base.m2 >= 0.,
			"invalid height moment"
		);
		let cell = base.cell(0)?;
		super::validate_cell(&cell, None, 1)?;
		check_total(&heights, cell.systems)?;
		Ok(Self { base, heights })
	}

	/// Adds a system at height `y` whose age is in `bucket`.
	///
	/// # Errors
	/// Returns an error if the height is not finite, the bucket does not exist, or the
	/// cell is full.
	pub fn add(&mut self, y: f32, populated: bool, bucket: usize) -> Result<()> {
		let index = band(y).context("nonfinite height")?;
		ensure!(bucket < super::BUCKETS, "invalid age bucket");
		ensure!(
			self.base.systems < u64::from(u32::MAX),
			"cell count exceeds u32"
		);
		self.base.add(y, populated, bucket);
		self.heights[index] += 1;
		Ok(())
	}

	/// Adds the systems of another part of the cell.
	///
	/// # Errors
	/// Returns an error if there would be more than the format can count. Nothing has
	/// changed then.
	pub fn merge(&mut self, other: &Self) -> Result<()> {
		ensure!(
			u32::try_from(self.base.systems + other.base.systems).is_ok(),
			"cell count exceeds u32"
		);
		self.base.merge(&other.base);
		for (count, increment) in self.heights.iter_mut().zip(other.heights) {
			*count += increment;
		}
		Ok(())
	}

	/// The stored form of the sums, for the cell with this index.
	///
	/// # Errors
	/// Returns an error if the counts cannot be represented.
	pub fn cell(&self, index: u16) -> Result<Cell> {
		Ok(Cell {
			base: self.base.cell(index)?,
			heights: self.heights,
		})
	}
}

/// The cells of tiles at one level, by column and row counted over the whole map.
pub type Summary = BTreeMap<(u32, u32), CellSum>;

/// Turns the cells of one level into those of the level above.
///
/// # Errors
/// Returns an error if a cell would have more systems than the format can count.
pub fn coarsen(summary: &Summary) -> Result<Summary> {
	let mut out = Summary::new();
	for (&(x, z), sum) in summary {
		out.entry((x >> 1, z >> 1)).or_default().merge(sum)?;
	}
	Ok(out)
}

/// Encodes a leaf tile like [`super::encode_leaf`], marked as format 2.
///
/// # Errors
/// Returns the same validation errors as [`super::encode_leaf`].
pub fn encode_leaf(id: TileId, systems: u64, records: &[System]) -> Result<Vec<u8>> {
	let mut out = super::encode_leaf(id, systems, records)?;
	out[..4].copy_from_slice(MAGIC);
	Ok(out)
}

/// The bytes of an aggregate of format 2, before compression.
///
/// # Errors
/// Returns an error for what [`super::encode_aggregate`] refuses, and if a height profile
/// does not add up to the systems of its cell.
pub fn encode_aggregate(id: TileId, child_mask: u8, cells: &[Cell]) -> Result<Vec<u8>> {
	super::validate_aggregate(id, child_mask, cells.len())?;
	let base: Vec<_> = cells.iter().map(|cell| cell.base).collect();
	let mut out = super::encode_aggregate(id, child_mask, &base)?;
	out[..4].copy_from_slice(MAGIC);
	for cell in cells {
		check_total(&cell.heights, cell.base.systems)?;
		write_profile(&mut out, &cell.heights)?;
	}
	Ok(out)
}

/// Append the runs of occupied bands.
pub(super) fn write_profile(out: &mut Vec<u8>, heights: &Heights) -> Result<()> {
	let runs = out.len();
	out.push(0);
	let mut i = 0;
	while i < BANDS {
		if heights[i] == 0 {
			i += 1;
			continue;
		}
		out[runs] += 1;
		let start = i;
		while i < BANDS && heights[i] != 0 {
			i += 1;
		}
		out.extend([u8::try_from(start)?, u8::try_from(i - start)?]);
		for count in &heights[start..i] {
			out.extend(count.to_le_bytes());
		}
	}
	Ok(())
}

pub(super) fn read_profile(extra: &mut &[u8]) -> Result<Heights> {
	let runs = usize::from(*extra.split_off_first().context("missing run count")?);
	ensure!(runs <= BANDS.div_ceil(2), "invalid run count");
	let mut heights = [0; BANDS];
	let mut next = 0;
	for _ in 0..runs {
		let header = extra.split_off(..2).context("short run header")?;
		let start = usize::from(header[0]);
		let len = usize::from(header[1]);
		let end = start + len;
		ensure!(
			start >= next && len != 0 && end <= BANDS,
			"invalid height run"
		);
		for count in &mut heights[start..end] {
			*count = u32::from_le_bytes(
				extra
					.split_off(..4)
					.context("short height count")?
					.try_into()?,
			);
			ensure!(*count > 0, "zero in occupied height run");
		}
		next = end + 1;
	}
	Ok(heights)
}

/// No cell is empty, so a profile without runs fails the total.
pub(super) fn read_cell(base: super::Cell, extra: &mut &[u8]) -> Result<Cell> {
	let heights = read_profile(extra)?;
	check_total(&heights, base.systems)?;
	Ok(Cell { base, heights })
}

/// Reads and checks a tile of format 2, after [`super::decompress`].
///
/// # Errors
/// Returns an error for any malformed input, and for a tile of another format.
pub fn decode(bytes: &[u8]) -> Result<Tile> {
	super::decode_as(
		bytes,
		*MAGIC,
		super::POPULATION_FLAGS,
		7..=MAX_PROFILE_BYTES,
		read_cell,
	)
}

/// Makes an aggregate of format 2 from a summary, like [`super::aggregate_tile`].
///
/// # Errors
/// Returns an error if a summary cell lies outside `id` or encoding fails.
pub fn aggregate_tile(id: TileId, summary: &Summary, child_mask: u8) -> Result<Encoded> {
	super::validate_aggregate(id, child_mask, summary.len())?;
	let mut cells = Vec::with_capacity(summary.len());
	let mut systems = 0u64;
	for (&(gx, gz), sum) in summary {
		ensure!(
			gx / GRID == id.x && gz / GRID == id.z,
			"cell outside tile {id:?}"
		);
		let cell = sum.cell(u16::try_from((gz % GRID) * GRID + gx % GRID)?)?;
		systems += u64::from(cell.base.systems);
		cells.push(cell);
	}
	cells.sort_unstable_by_key(|cell| cell.base.index);
	Ok(Encoded {
		id,
		kind: Kind::Aggregate,
		systems,
		payload: compress(&encode_aggregate(id, child_mask, &cells)?)?,
	})
}

/// Makes a leaf of format 2, like [`super::leaf_tile`].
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

impl Pyramid {
	/// Counts systems in the cells of tiles at `level`, for format 2.
	///
	/// # Errors
	/// Returns an error if the level does not exist, a system is outside the root tile,
	/// or a cell is full.
	pub fn summarize_v2(&self, systems: &[System], level: u8) -> Result<Summary> {
		ensure!(level <= MAX_LEVEL, "invalid summary level");
		let mut out = Summary::new();
		for system in systems {
			let fine = system.fine().context("system outside the root square")?;
			out.entry(fine.cell(level)).or_default().add(
				system.y,
				system.populated(),
				self.edges.bucket(system.day),
			)?;
		}
		Ok(out)
	}

	/// Does the same as [`Pyramid::subtree`], in format 2.
	///
	/// # Errors
	/// Returns an error if a leaf would have systems that are not sorted or not unique, or if
	/// encoding or `emit` fails. A system outside the root tile is an error too, unless `id`
	/// itself becomes a leaf.
	pub fn subtree_v2(
		&self,
		id: TileId,
		systems: &[System],
		emit: &mut dyn FnMut(Encoded) -> Result<()>,
	) -> Result<()> {
		ensure!(
			id.valid() && self.max_level <= MAX_LEVEL,
			"invalid pyramid level"
		);
		self.subtree_with(id, systems, emit, &|id, rows, mask| match mask {
			None => leaf_tile(id, rows),
			Some(mask) => aggregate_tile(id, &self.summarize_v2(rows, id.level)?, mask),
		})
	}
}
