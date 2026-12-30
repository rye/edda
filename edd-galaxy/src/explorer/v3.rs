//! Format 3 adds the systems without a scan to format 2: a flag for each system in a
//! leaf, and a second height profile for each cell of an aggregate.
use super::{
	AgeEdges, Encoded, GRID, Kind, MAX_LEAF_RECORDS, MAX_LEVEL, POPULATION_FLAGS, Pyramid, System,
	TileId, compress,
	v2::{self, Heights, MAX_PROFILE_BYTES},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

pub const FORMAT: i16 = 3;
/// Bit 2 of the flags in a leaf: nobody's scan of the system is on file.
pub const UNSCANNED: u8 = 4;
const MAGIC: &[u8; 4] = b"EGT3";
pub const MAX_AGGREGATE_BYTES: usize =
	v2::MAX_AGGREGATE_BYTES + super::GRID_CELLS * MAX_PROFILE_BYTES;

/// How a build found out which systems have no scan on file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnscannedCheck {
	/// No reported number of bodies, and no star or planet in the catalog.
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

/// The manifest JSON for a generation with outer `format = 3`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
	#[serde(flatten, deserialize_with = "read_known")]
	pub known: v2::Manifest,
	/// Systems without a scan, decimal.
	pub unscanned: String,
	pub unscanned_check: UnscannedCheck,
}

// As in format 2: let Value restore the numbers that flattening buffers as maps.
fn read_known<'de, D: Deserializer<'de>>(d: D) -> Result<v2::Manifest, D::Error> {
	serde_json::from_value(serde_json::Value::deserialize(d)?).map_err(serde::de::Error::custom)
}

impl Manifest {
	#[must_use]
	pub fn new(edges: &AgeEdges, check: UnscannedCheck) -> Self {
		Self {
			known: v2::Manifest::new(edges),
			unscanned: "0".into(),
			unscanned_check: check,
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
	/// Everything known in the cell, scanned or not.
	pub known: v2::Cell,
	/// Of those, the systems without a scan.
	pub unscanned: Heights,
}

pub type Tile = super::Decoded<Cell>;

fn check_part(unscanned: &Heights, known: &Heights) -> Result<()> {
	ensure!(
		unscanned.iter().zip(known).all(|(part, all)| part <= all),
		"more unscanned systems than systems at a height"
	);
	Ok(())
}

/// Mergeable counts of one global cell, before leaf truncation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CellSum {
	known: v2::CellSum,
	unscanned: Heights,
}

impl CellSum {
	/// The counts for checkpoint writers.
	#[must_use]
	pub fn parts(&self) -> (&v2::CellSum, &Heights) {
		(&self.known, &self.unscanned)
	}

	/// Restore a nonempty cell from a versioned checkpoint.
	///
	/// # Errors
	/// Rejects more unscanned systems than systems.
	pub fn from_parts(known: v2::CellSum, unscanned: Heights) -> Result<Self> {
		check_part(&unscanned, known.parts().1)?;
		Ok(Self { known, unscanned })
	}

	/// Adds a system to the sums, and to the second profile if nobody's scan of it is on
	/// file.
	///
	/// # Errors
	/// As for [`v2::CellSum::add`].
	pub fn add(&mut self, system: &System, bucket: usize) -> Result<()> {
		self.known.add(system.y, system.populated(), bucket)?;
		if system.unscanned() {
			self.unscanned[v2::band(system.y).context("nonfinite height")?] += 1;
		}
		Ok(())
	}

	/// Adds the sums and both height profiles of another part of the cell.
	///
	/// # Errors
	/// As for [`v2::CellSum::merge`], before changing either count.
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

pub type Summary = BTreeMap<(u32, u32), CellSum>;

/// Merge each 2 × 2 block of global cells into its parent.
///
/// # Errors
/// Rejects overflowing parent cells.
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

/// The columns of format 1, then for each cell the height profile of all systems and that
/// of the unscanned ones. The second has no runs if there are none.
///
/// # Errors
/// Rejects invalid columns and inconsistent counts.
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

/// Decodes a tile of format 3, and checks it.
///
/// # Errors
/// Rejects other versions, invalid columns and noncanonical or inconsistent runs.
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

/// Encodes an aggregate from a summary at `id`'s cell size.
///
/// # Errors
/// Rejects invalid summaries and cells outside this tile.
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

/// As [`super::leaf_tile`], in this format.
///
/// # Errors
/// Returns an error if the retained records cannot be encoded.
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
	/// Summarize deduplicated rows before limiting leaf records.
	///
	/// # Errors
	/// Rejects invalid levels, unplaced systems and overflowing cells.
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

	/// Like [`Pyramid::subtree`], for sorted, unique rows of a format-3 generation.
	///
	/// # Errors
	/// Returns an error if aggregation, encoding or emission fails.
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
