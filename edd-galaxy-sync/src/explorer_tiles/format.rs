//! One codec for a whole generation, from scratch records to the manifest.
use super::{options::check_name, state::STATE_VERSION};
use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use edd_galaxy::explorer::{
	self, AgeEdges, CellSum, Encoded, FORMAT, Manifest, Pyramid, SUMMARY_RECORD_BYTES, Summary,
	System, TileId, coarsen, v2,
	v3::{self, UnscannedCheck},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Format {
	#[serde(rename = "format")]
	pub(super) number: i16,
	height_edges_ly: Option<[i16; v2::BANDS - 1]>,
	/// Only in format 3. Absent, not null, in the checkpoints of the others.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	unscanned_check: Option<UnscannedCheck>,
}

impl Format {
	pub(super) fn new(format: i16, check: UnscannedCheck) -> Result<Self> {
		ensure!(
			matches!(format, FORMAT | v2::FORMAT | v3::FORMAT),
			"unsupported format"
		);
		Ok(Self {
			number: format,
			height_edges_ly: (format != FORMAT).then_some(v2::HEIGHT_EDGES_LY),
			unscanned_check: (format == v3::FORMAT).then_some(check),
		})
	}

	/// Whether a stored codec is one that this program would make.
	pub(super) fn is_current(self) -> Result<bool> {
		let check = self.unscanned_check.unwrap_or(UnscannedCheck::Bodies);
		Ok(self == Self::new(self.number, check)?)
	}

	/// The first setting in which the format of a build differs from the one asked for.
	pub(super) fn mismatch(self, asked: Self) -> Option<String> {
		if self.number != asked.number {
			return Some(format!(
				"it has --format {}, and this command --format {}",
				self.number, asked.number
			));
		}
		if let (Some(this), Some(asked)) = (self.unscanned_check, asked.unscanned_check)
			&& this != asked
		{
			return Some(format!(
				"it has --unscanned-check {}, and this command --unscanned-check {}",
				check_name(this),
				check_name(asked)
			));
		}
		(self != asked).then(|| "its height bands are those of another release".into())
	}

	/// What the scan has to find out, if it looks for systems without a scan.
	pub(super) fn unscanned_check(self) -> Option<UnscannedCheck> {
		self.unscanned_check
	}

	pub(super) fn binding(self, leaf_cap: usize) -> Value {
		json!({"version": STATE_VERSION, "codec": self, "leaf_cap": leaf_cap})
	}

	pub(super) fn manifest(
		self,
		base: Manifest,
		unscanned: u64,
		midnight: NaiveDate,
	) -> Result<Value> {
		let edges = AgeEdges::new(midnight)?;
		if let Some(check) = self.unscanned_check {
			let mut manifest = v3::Manifest::new(&edges, check);
			manifest.known.base = base;
			manifest.unscanned = unscanned.to_string();
			return Ok(serde_json::to_value(manifest)?);
		}
		if self.number == FORMAT {
			return Ok(serde_json::to_value(base)?);
		}
		let mut manifest = v2::Manifest::new(&edges);
		manifest.base = base;
		Ok(serde_json::to_value(manifest)?)
	}

	pub(super) fn subtree(
		self,
		pyramid: &Pyramid,
		id: TileId,
		systems: &[System],
		emit: &mut dyn FnMut(Encoded) -> Result<()>,
	) -> Result<()> {
		match self.number {
			FORMAT => pyramid.subtree(id, systems, emit),
			v2::FORMAT => pyramid.subtree_v2(id, systems, emit),
			_ => pyramid.subtree_v3(id, systems, emit),
		}
	}

	pub(super) fn leaf(self, pyramid: &Pyramid, id: TileId, systems: &[System]) -> Result<Encoded> {
		match self.number {
			FORMAT => pyramid.leaf(id, systems),
			v2::FORMAT => pyramid.leaf_v2(id, systems),
			_ => pyramid.leaf_v3(id, systems),
		}
	}

	pub(super) fn summarize(
		self,
		pyramid: &Pyramid,
		systems: &[System],
		level: u8,
	) -> Result<Cells> {
		Ok(match self.number {
			FORMAT => Cells::Base(pyramid.summarize(systems, level)),
			v2::FORMAT => Cells::Height(pyramid.summarize_v2(systems, level)?),
			_ => Cells::Unscanned(pyramid.summarize_v3(systems, level)?),
		})
	}

	pub(super) fn record_size(self) -> usize {
		SUMMARY_RECORD_BYTES
			+ match self.number {
				FORMAT => 0,
				v2::FORMAT => size_of::<v2::Heights>(),
				_ => 2 * size_of::<v2::Heights>(),
			}
	}

	// Each file is self-describing even if copied from another build.
	pub(super) fn header(self, partition: u16) -> Vec<u8> {
		let mut bytes = b"EGS".to_vec();
		bytes.extend(STATE_VERSION.to_le_bytes());
		bytes.extend(self.number.to_le_bytes());
		bytes.extend(partition.to_le_bytes());
		if let Some(edges) = self.height_edges_ly {
			bytes.extend(edges.into_iter().flat_map(i16::to_le_bytes));
		}
		bytes
	}

	pub(super) fn restore(self, partition: u16, bytes: &[u8]) -> Result<Cells> {
		let header = self.header(partition);
		let records = bytes
			.strip_prefix(&header[..])
			.context("wrong scratch summary version, partition or height edges")?;
		let mut cells = self.empty();
		let mut chunks = records.chunks_exact(self.record_size());
		for record in &mut chunks {
			let (base, counts) = record.split_at(SUMMARY_RECORD_BYTES);
			let (key, sum) = CellSum::from_bytes(base);
			let tile = TileId::of_partition(partition);
			let side = explorer::GRID / 2;
			ensure!(
				key.0 / side == tile.x && key.1 / side == tile.z,
				"cell outside partition"
			);
			let heights = |at: usize| -> v2::Heights {
				std::array::from_fn(|i| u32::from_le_bytes(counts.as_chunks::<4>().0[at + i]))
			};
			let fresh = match &mut cells {
				Cells::Base(map) => map.insert(key, sum).is_none(),
				Cells::Height(map) => map
					.insert(key, v2::CellSum::from_parts(sum, heights(0))?)
					.is_none(),
				Cells::Unscanned(map) => {
					let known = v2::CellSum::from_parts(sum, heights(0))?;
					map.insert(key, v3::CellSum::from_parts(known, heights(v2::BANDS))?)
						.is_none()
				}
			};
			ensure!(fresh, "duplicate summary cell");
		}
		ensure!(chunks.remainder().is_empty(), "torn scratch summary");
		Ok(cells)
	}

	pub(super) fn empty(self) -> Cells {
		match self.number {
			FORMAT => Cells::Base(Summary::new()),
			v2::FORMAT => Cells::Height(v2::Summary::new()),
			_ => Cells::Unscanned(v3::Summary::new()),
		}
	}
}

pub(super) enum Cells {
	Base(Summary),
	Height(v2::Summary),
	Unscanned(v3::Summary),
}

impl Cells {
	pub(super) fn append(&self, bytes: &mut Vec<u8>) {
		match self {
			Self::Base(map) => {
				for (&(x, z), sum) in map {
					bytes.extend(sum.to_bytes(x, z));
				}
			}
			Self::Height(map) => {
				for (&(x, z), sum) in map {
					let (base, heights) = sum.parts();
					bytes.extend(base.to_bytes(x, z));
					bytes.extend(heights.iter().copied().flat_map(u32::to_le_bytes));
				}
			}
			Self::Unscanned(map) => {
				for (&(x, z), sum) in map {
					let (known, unscanned) = sum.parts();
					let (base, heights) = known.parts();
					bytes.extend(base.to_bytes(x, z));
					let counts = heights.iter().chain(unscanned);
					bytes.extend(counts.copied().flat_map(u32::to_le_bytes));
				}
			}
		}
	}

	pub(super) fn into_base(self) -> Summary {
		match self {
			Self::Base(map) => map,
			Self::Height(map) => map
				.into_iter()
				.map(|(key, sum)| (key, *sum.parts().0))
				.collect(),
			Self::Unscanned(map) => map
				.into_iter()
				.map(|(key, sum)| (key, *sum.parts().0.parts().0))
				.collect(),
		}
	}

	pub(super) fn merge(&mut self, child: Self) -> Result<()> {
		match (self, child) {
			(Self::Base(map), Self::Base(child)) => {
				for (key, sum) in child {
					map.entry(key).or_default().merge(&sum);
				}
			}
			(Self::Height(map), Self::Height(child)) => {
				for (key, sum) in child {
					map.entry(key).or_default().merge(&sum)?;
				}
			}
			(Self::Unscanned(map), Self::Unscanned(child)) => {
				for (key, sum) in child {
					map.entry(key).or_default().merge(&sum)?;
				}
			}
			_ => bail!("mixed summary formats"),
		}
		Ok(())
	}

	pub(super) fn aggregate(
		&self,
		pyramid: &Pyramid,
		id: TileId,
		mask: u8,
		out: &mut Vec<Encoded>,
	) -> Result<Self> {
		Ok(match self {
			Self::Base(map) => {
				out.push(pyramid.aggregate(id, map, mask)?);
				Self::Base(coarsen(map))
			}
			Self::Height(map) => {
				out.push(pyramid.aggregate_v2(id, map, mask)?);
				Self::Height(v2::coarsen(map)?)
			}
			Self::Unscanned(map) => {
				out.push(pyramid.aggregate_v3(id, map, mask)?);
				Self::Unscanned(v3::coarsen(map)?)
			}
		})
	}
}
