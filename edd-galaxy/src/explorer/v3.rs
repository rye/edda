//! Format 3 of the map tiles: it adds which systems nobody has shared a scan of.
//!
//! A leaf has a flag for each such system, [`UNSCANNED`]. A cell of an aggregate has a
//! second height profile, which counts only these systems. Everything else is as in
//! format 2, in the module [`v2`]. All tiles of a generation must have the same format.
//!
//! The builder decides which systems count. [`UnscannedCheck`] says how it found out.
use super::{
	AgeEdges, Encoded, GRID, Kind, MAX_LEAF_RECORDS, MAX_LEVEL, POPULATION_FLAGS, Pyramid, System,
	TileId, compress,
	v2::{self, Heights, MAX_PROFILE_BYTES},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

/// The number of this format.
pub const FORMAT: i16 = 3;
/// The bit in [`System::flags`] that says that nobody's scan of the system is on file.
pub const UNSCANNED: u8 = 4;
const MAGIC: &[u8; 4] = b"EGT3";
/// No aggregate of this format is longer than this, before compression.
pub const MAX_AGGREGATE_BYTES: usize =
	v2::MAX_AGGREGATE_BYTES + super::GRID_CELLS * MAX_PROFILE_BYTES;

/// How a build found out which systems have no scan on file.
///
/// With both, a system where somebody is known to live never counts as unscanned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnscannedCheck {
	/// No reported number of bodies, and no star or planet in the schema `galaxy`.
	Bodies,
	/// Only no reported number of bodies. Includes systems with scans from before the
	/// number was reported.
	Totals,
}

impl UnscannedCheck {
	/// The name in the manifest, the database and requests.
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Bodies => "bodies",
			Self::Totals => "totals",
		}
	}
}

/// Describes a generation of format 3 to its readers.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
	/// What format 2 has too.
	#[serde(flatten, deserialize_with = "read_known")]
	pub known: v2::Manifest,
	/// How many systems have no scan on file, as decimal text.
	pub unscanned: String,
	/// How the build found them.
	pub unscanned_check: UnscannedCheck,
}

// As in format 2: let Value restore the numbers that flattening buffers as maps.
fn read_known<'de, D: Deserializer<'de>>(d: D) -> Result<v2::Manifest, D::Error> {
	serde_json::from_value(serde_json::Value::deserialize(d)?).map_err(serde::de::Error::custom)
}

impl Manifest {
	/// A manifest for a build with these edges, with all counts still at zero.
	#[must_use]
	pub fn new(edges: &AgeEdges, check: UnscannedCheck) -> Self {
		Self {
			known: v2::Manifest::new(edges),
			unscanned: "0".into(),
			unscanned_check: check,
		}
	}
}

/// A cell of an aggregate of format 3.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
	/// The counts of all systems in the cell, scanned or not.
	pub known: v2::Cell,
	/// The height profile of the systems without a scan. They are also in
	/// [`known`](Self::known).
	pub unscanned: Heights,
}

/// A decoded tile of format 3.
pub type Tile = super::Decoded<Cell>;

fn check_part(unscanned: &Heights, known: &Heights) -> Result<()> {
	ensure!(
		unscanned.iter().zip(known).all(|(part, all)| part <= all),
		"more unscanned systems than systems at a height"
	);
	Ok(())
}

/// The counts of a cell while a build adds systems to it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CellSum {
	known: v2::CellSum,
	unscanned: Heights,
}

impl CellSum {
	/// The parts of the sums, for a program that saves them in its working files.
	#[must_use]
	pub fn parts(&self) -> (&v2::CellSum, &Heights) {
		(&self.known, &self.unscanned)
	}

	/// Puts the sums together again from [`parts`](Self::parts).
	///
	/// # Errors
	/// Returns an error if a band has more unscanned systems than systems.
	pub fn from_parts(known: v2::CellSum, unscanned: Heights) -> Result<Self> {
		check_part(&unscanned, known.parts().1)?;
		Ok(Self { known, unscanned })
	}

	/// Adds a system whose age is in `bucket`.
	///
	/// # Errors
	/// Returns the errors of [`v2::CellSum::add`].
	pub fn add(&mut self, system: &System, bucket: usize) -> Result<()> {
		self.known.add(system.y, system.populated(), bucket)?;
		if system.unscanned() {
			self.unscanned[v2::band(system.y).context("nonfinite height")?] += 1;
		}
		Ok(())
	}

	/// Adds the systems of another part of the cell.
	///
	/// # Errors
	/// Returns the errors of [`v2::CellSum::merge`]. Nothing has changed then.
	pub fn merge(&mut self, other: &Self) -> Result<()> {
		self.known.merge(&other.known)?;
		// Each is at most the known count, which has just been checked.
		for (count, increment) in self.unscanned.iter_mut().zip(other.unscanned) {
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
			known: self.known.cell(index)?,
			unscanned: self.unscanned,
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

/// Encodes a leaf tile like [`super::encode_leaf`], marked as format 3.
///
/// # Errors
/// Returns the same validation errors as [`super::encode_leaf`], but allows [`UNSCANNED`].
pub fn encode_leaf(id: TileId, systems: u64, records: &[System]) -> Result<Vec<u8>> {
	let mut out = super::encode_leaf_as(id, systems, records, POPULATION_FLAGS | UNSCANNED)?;
	out[..4].copy_from_slice(MAGIC);
	Ok(out)
}

/// The bytes of an aggregate of format 3, before compression.
///
/// # Errors
/// Returns an error for what [`v2::encode_aggregate`] refuses, and if a band has more
/// unscanned systems than systems.
pub fn encode_aggregate(id: TileId, child_mask: u8, cells: &[Cell]) -> Result<Vec<u8>> {
	super::validate_aggregate(id, child_mask, cells.len())?;
	let base: Vec<_> = cells.iter().map(|cell| cell.known.base).collect();
	let mut out = super::encode_aggregate(id, child_mask, &base)?;
	out[..4].copy_from_slice(MAGIC);
	for cell in cells {
		v2::check_total(&cell.known.heights, cell.known.base.systems)?;
		check_part(&cell.unscanned, &cell.known.heights)?;
		v2::write_profile(&mut out, &cell.known.heights)?;
		v2::write_profile(&mut out, &cell.unscanned)?;
	}
	Ok(out)
}

/// Reads and checks a tile of format 3, after [`super::decompress`].
///
/// # Errors
/// Returns an error for any malformed input, and for a tile of another format.
pub fn decode(bytes: &[u8]) -> Result<Tile> {
	super::decode_as(
		bytes,
		*MAGIC,
		POPULATION_FLAGS | UNSCANNED,
		8..=2 * MAX_PROFILE_BYTES,
		|base, extra| {
			let known = v2::read_cell(base, extra)?;
			let unscanned = v2::read_profile(extra)?;
			check_part(&unscanned, &known.heights)?;
			Ok(Cell { known, unscanned })
		},
	)
}

/// Makes an aggregate of format 3 from a summary, like [`super::aggregate_tile`].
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
		systems += u64::from(cell.known.base.systems);
		cells.push(cell);
	}
	cells.sort_unstable_by_key(|cell| cell.known.base.index);
	Ok(Encoded {
		id,
		kind: Kind::Aggregate,
		systems,
		payload: compress(&encode_aggregate(id, child_mask, &cells)?)?,
	})
}

/// Makes a leaf of format 3, like [`super::leaf_tile`].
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
	/// Counts systems in the cells of tiles at `level`, for format 3.
	///
	/// # Errors
	/// Returns an error if the level does not exist, a system is outside the root tile,
	/// or a cell is full.
	pub fn summarize_v3(&self, systems: &[System], level: u8) -> Result<Summary> {
		ensure!(level <= MAX_LEVEL, "invalid summary level");
		let mut out = Summary::new();
		for system in systems {
			let fine = system.fine().context("system outside the root square")?;
			out.entry(fine.cell(level))
				.or_default()
				.add(system, self.edges.bucket(system.day))?;
		}
		Ok(out)
	}

	/// Does the same as [`Pyramid::subtree`], in format 3.
	///
	/// # Errors
	/// Returns an error if a leaf would have systems that are not sorted or not unique, or if
	/// encoding or `emit` fails. A system outside the root tile is an error too, unless `id`
	/// itself becomes a leaf.
	pub fn subtree_v3(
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
			Some(mask) => aggregate_tile(id, &self.summarize_v3(rows, id.level)?, mask),
		})
	}
}
