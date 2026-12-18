//! Sample-based planning numbers, not hard limits. See EXPLORER-HEIGHT-BUILD.md.
use super::{
	BTreeMap, Encoded, FLUSH_BYTES, Format, LEAF_RECORD_BYTES, PARTITION_LEVEL, PARTITIONS,
	Pyramid, Result, System, TileCounts, TileId, Value, WRITE_BATCH_BYTES, explorer, json, scratch,
};

#[derive(Default)]
pub(super) struct Sample {
	tiles: TileCounts,
	leaf: u64,
	aggregate: u64,
	// The builder buffers either one subtree or all upper tiles.
	buffered: BTreeMap<Option<u16>, u64>,
}

impl Sample {
	pub(super) fn measure(codec: Format, pyramid: &Pyramid, systems: &[System]) -> Result<Self> {
		let mut sample = Self::default();
		let mut count = |tile: Encoded| {
			let bytes = tile.payload.len() as u64;
			*sample.buffered.entry(tile.id.partition()).or_default() += bytes;
			match tile.kind {
				explorer::Kind::Aggregate => {
					sample.tiles.aggregate += 1;
					sample.aggregate += bytes;
				}
				explorer::Kind::Leaf => {
					sample.tiles.leaf += 1;
					sample.leaf += bytes;
				}
			}
			Ok(())
		};
		if systems.is_empty() {
			count(codec.leaf(pyramid, TileId::ROOT, systems)?)?;
		} else {
			codec.subtree(pyramid, TileId::ROOT, systems, &mut count)?;
		}
		Ok(sample)
	}

	#[expect(clippy::cast_precision_loss, reason = "approximate byte projections")]
	pub(super) fn project(
		&self,
		report: &mut Value,
		codec: Format,
		systems: &[System],
		budget: Budget,
	) {
		let Budget {
			scale,
			read,
			range_bytes,
			existing,
			reserve,
		} = budget;
		let mut counts = vec![0usize; PARTITIONS];
		let mut buckets = [0usize; 256];
		for system in systems {
			if let Some(fine) = system.fine() {
				counts[usize::from(fine.partition())] += 1;
			}
			buckets[usize::from(scratch::bucket(system.address))] += 1;
		}
		let largest = *counts.iter().max().unwrap_or(&0) as f64 * scale;
		let bucket = *buckets.iter().max().unwrap_or(&0) as f64 * scale;
		let n = systems.len() as f64 * scale;
		let raw = read as f64 * scale * LEAF_RECORD_BYTES as f64;
		let sorted = n * LEAF_RECORD_BYTES as f64;
		// Each level-6 tile covers at most 32 × 32 level-5 cells.
		let summary = n.min((PARTITIONS * 1024) as f64) * codec.record_size() as f64
			+ PARTITIONS as f64 * codec.header(0).len() as f64;
		let scratch =
			sorted + raw.max(summary + largest * LEAF_RECORD_BYTES as f64) + 16. * 1_048_576.;
		let buffered = *self.buffered.values().max().unwrap_or(&0) as f64 * scale;
		let copies = f64::from(explorer::MAX_LEVEL - PARTITION_LEVEL + 1);
		let build = buffered
			+ 2. * copies * largest * size_of::<System>() as f64
			+ 2. * WRITE_BATCH_BYTES as f64;
		let scan = 2. * FLUSH_BYTES as f64 + 4. * range_bytes as f64;
		let memory = scan
			.max(build)
			.max(bucket * 4. * size_of::<System>() as f64)
			+ 64. * 1_048_576.;
		let payload = (self.leaf + self.aggregate) as f64 * scale;
		let database = 1.25 * payload
			+ 512. * (self.tiles.aggregate + self.tiles.leaf) as f64 * scale
			+ 4. * 1_048_576.;
		let wal = 2. * database;
		let per_system = (!systems.is_empty()).then(|| self.leaf as f64 / systems.len() as f64);
		let fields = json!({
			"sample_tiles":self.tiles,"sample_leaf_payload_bytes":self.leaf,"sample_aggregate_payload_bytes":self.aggregate,
			"leaf_payload_bytes_per_system":per_system,"projected_leaf_payload_bytes":self.leaf as f64*scale,
			"projected_aggregate_payload_bytes":self.aggregate as f64*scale,
			"projected_payload_bytes":payload,"projected_scratch_bytes":scratch,
			"projected_peak_memory_bytes":memory,"projected_database_growth_bytes":database,
			"existing_tile_relation_bytes":existing,"projected_overlap_bytes":existing as f64+database,
			"projected_wal_bytes":wal,"reserve_bytes_per_volume":reserve,
			"scratch_free_bytes_needed":scratch+reserve as f64,
			"database_free_bytes_needed":database+wal+reserve as f64,
			"shared_free_bytes_needed":scratch+database+wal+reserve as f64,
		});
		report
			.as_object_mut()
			.expect("report object")
			.extend(fields.as_object().expect("budget fields").clone());
	}
}

#[derive(Clone, Copy)]
pub(super) struct Budget {
	pub scale: f64,
	pub read: usize,
	pub range_bytes: u64,
	pub existing: u64,
	pub reserve: u64,
}
