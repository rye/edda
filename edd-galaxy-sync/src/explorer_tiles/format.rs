//! One codec for a whole generation, from scratch records to the manifest.
use super::state::STATE_VERSION;
use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use edd_galaxy::explorer::{
	self, AgeEdges, CellSum, Encoded, FORMAT, Manifest, Pyramid, SUMMARY_RECORD_BYTES, Summary,
	System, TileId, coarsen, v2,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Format {
	pub(super) format: i16,
	height_edges_ly: Option<[i16; v2::BANDS - 1]>,
}

impl Format {
	pub(super) fn new(format: i16) -> Result<Self> {
		ensure!(matches!(format, FORMAT | v2::FORMAT), "unsupported format");
		Ok(Self {
			format,
			height_edges_ly: (format == v2::FORMAT).then_some(v2::HEIGHT_EDGES_LY),
		})
	}

	pub(super) fn binding(self, leaf_cap: usize) -> Value {
		json!({"version": STATE_VERSION, "codec": self, "leaf_cap": leaf_cap})
	}

	pub(super) fn manifest(self, base: Manifest, midnight: NaiveDate) -> Result<Value> {
		if self.format == FORMAT {
			return Ok(serde_json::to_value(base)?);
		}
		let mut manifest = v2::Manifest::new(&AgeEdges::new(midnight)?);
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
		if self.format == FORMAT {
			pyramid.subtree(id, systems, emit)
		} else {
			pyramid.subtree_v2(id, systems, emit)
		}
	}

	pub(super) fn leaf(self, pyramid: &Pyramid, id: TileId, systems: &[System]) -> Result<Encoded> {
		if self.format == FORMAT {
			pyramid.leaf(id, systems)
		} else {
			pyramid.leaf_v2(id, systems)
		}
	}

	pub(super) fn summarize(
		self,
		pyramid: &Pyramid,
		systems: &[System],
		level: u8,
	) -> Result<Cells> {
		Ok(if self.format == FORMAT {
			Cells::Base(pyramid.summarize(systems, level))
		} else {
			Cells::Height(pyramid.summarize_v2(systems, level)?)
		})
	}

	pub(super) fn record_size(self) -> usize {
		SUMMARY_RECORD_BYTES
			+ if self.format == FORMAT {
				0
			} else {
				size_of::<v2::Heights>()
			}
	}

	// Each file is self-describing even if copied from another build.
	pub(super) fn header(self, partition: u16) -> Vec<u8> {
		let mut bytes = b"EGS".to_vec();
		bytes.extend(STATE_VERSION.to_le_bytes());
		bytes.extend(self.format.to_le_bytes());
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
			let fresh = match &mut cells {
				Cells::Base(map) => map.insert(key, sum).is_none(),
				Cells::Height(map) => {
					let heights =
						std::array::from_fn(|i| u32::from_le_bytes(counts.as_chunks::<4>().0[i]));
					map.insert(key, v2::CellSum::from_parts(sum, heights)?)
						.is_none()
				}
			};
			ensure!(fresh, "duplicate summary cell");
		}
		ensure!(chunks.remainder().is_empty(), "torn scratch summary");
		Ok(cells)
	}

	pub(super) fn empty(self) -> Cells {
		if self.format == FORMAT {
			Cells::Base(Summary::new())
		} else {
			Cells::Height(v2::Summary::new())
		}
	}
}

pub(super) enum Cells {
	Base(Summary),
	Height(v2::Summary),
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
		}
	}

	pub(super) fn into_base(self) -> Summary {
		match self {
			Self::Base(map) => map,
			Self::Height(map) => map
				.into_iter()
				.map(|(key, sum)| (key, *sum.parts().0))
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
		})
	}
}
