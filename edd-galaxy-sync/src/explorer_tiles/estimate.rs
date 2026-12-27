//! Sample-based planning numbers, not hard limits. See EXPLORER-HEIGHT-BUILD.md.
use super::{
	builder::{Builder, Outcome},
	density::Density,
	format::Format,
	options::check_name,
	pacing::Ranges,
	scan::{FLUSH_BYTES, Read, classify, read_range},
	scratch::{self, dedupe},
	writing::WRITE_BATCH_BYTES,
};
use crate::database::tiles as stored;
use anyhow::Result;
use edd_galaxy::explorer::{
	self, AgeEdges, Encoded, LEAF_RECORD_BYTES, MAX_LEVEL, PARTITIONS, Pyramid, System, TileCounts,
	TileId,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Of a cell of an aggregate tile, if the sample is too small to have one.
const CELL_BYTES: f64 = 64.;
/// For memory that the allocator keeps after lists have grown or are dropped. Builds of
/// partitions with millions of systems peaked above the sum of what they hold at once.
const ALLOCATOR_FACTOR: f64 = 1.35;

#[derive(Default)]
pub(super) struct Sample {
	tiles: TileCounts,
	leaf: u64,
	aggregate: u64,
	/// Payload of the aggregate tiles of each level.
	levels: [u64; MAX_LEVEL as usize],
	leaf_cap: usize,
}

impl Sample {
	pub(super) fn measure(codec: Format, pyramid: &Pyramid, systems: &[System]) -> Result<Self> {
		let mut sample = Self {
			leaf_cap: pyramid.leaf_cap,
			..Self::default()
		};
		let mut count = |tile: Encoded| {
			let bytes = tile.payload.len() as u64;
			match tile.kind {
				explorer::Kind::Aggregate => {
					sample.tiles.aggregate += 1;
					sample.aggregate += bytes;
					sample.levels[usize::from(tile.id.level)] += bytes;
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
		// Scaling the tiles of the sample would count upper ones that can't exist, since a
		// tile has only so many cells, however many systems are in them.
		let sampled = Density::new(systems, 1., self.leaf_cap);
		let density = Density::new(systems, scale, self.leaf_cap);
		let cell_bytes = self
			.levels
			.iter()
			.zip(sampled.cells)
			.filter(|&(_, cells)| cells > 0.)
			.map(|(&bytes, cells)| bytes as f64 / cells)
			.reduce(f64::max)
			.unwrap_or(CELL_BYTES);
		let system_bytes = self.leaf as f64 / systems.len().max(1) as f64;
		// The builder holds the tiles of one partition or of all levels above, and with a
		// partition its file, its systems and the lists of one path down to a leaf. A list
		// that grows can have twice the space that it needs.
		let build = density
			.partitions
			.iter()
			.map(|partition| {
				(partition.systems + 2. * partition.path) * size_of::<System>() as f64
					+ partition.systems * (LEAF_RECORD_BYTES as f64 + system_bytes)
					+ partition.cells * cell_bytes
			})
			.fold(density.upper_cells * cell_bytes, f64::max)
			+ 2. * WRITE_BATCH_BYTES as f64;
		let scan = 2. * FLUSH_BYTES as f64 + 4. * range_bytes as f64;
		let memory = scan
			.max(build * ALLOCATOR_FACTOR)
			.max(bucket * 4. * size_of::<System>() as f64)
			+ 64. * 1_048_576.;
		let aggregate =
			(self.aggregate as f64 * scale).min(density.cells.iter().sum::<f64>() * cell_bytes);
		let payload = self.leaf as f64 * scale + aggregate;
		let database = 1.25 * payload
			+ 512. * (self.tiles.aggregate + self.tiles.leaf) as f64 * scale
			+ 4. * 1_048_576.;
		let wal = 2. * database;
		let per_system = (!systems.is_empty()).then(|| self.leaf as f64 / systems.len() as f64);
		let fields = json!({
			"sample_tiles":self.tiles,"sample_leaf_payload_bytes":self.leaf,"sample_aggregate_payload_bytes":self.aggregate,
			"leaf_payload_bytes_per_system":per_system,"projected_leaf_payload_bytes":self.leaf as f64*scale,
			"projected_aggregate_payload_bytes":aggregate,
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

impl Builder<'_> {
	/// Reads ranges spread across the heap and builds tiles in memory.
	pub(super) async fn sample(&mut self) -> Result<Outcome> {
		let codec = self.codec()?;
		let (blocks, block_size) = stored::heap_blocks(&mut self.db).await?;
		let midnight = stored::today(&mut self.db).await?;
		let range_blocks = self.options.blocks();
		let total_ranges = blocks.div_ceil(range_blocks);
		let wanted = self.options.limit_ranges.unwrap_or(64).min(total_ranges);
		let mut systems = Vec::new();
		let mut missing = 0u64;
		let (mut rows, mut outside, mut invalid, mut read_blocks) = (0u64, 0, 0, 0);
		let started = Instant::now();
		let (mut reading, mut resting) = (Duration::ZERO, Duration::ZERO);
		let timeout = Duration::from_secs(self.options.statement_timeout_seconds);
		let mut ranges = Ranges::new(range_blocks, None);
		let mut unscanned = 0u64;
		for i in 0..wanted {
			if self.stopped() {
				break;
			}
			let start = i * total_ranges / wanted * range_blocks;
			let asked = (start + ranges.blocks()).min(blocks);
			let read = Instant::now();
			let Some((batch, end)) =
				read_range(&mut self.db, start, asked, codec, self.options, self.stop).await?
			else {
				break;
			};
			let read = read.elapsed();
			reading += read;
			ranges.note(asked - start, end - start, read, timeout);
			read_blocks += end - start;
			self.ranges += 1;
			for row in &batch {
				rows += 1;
				match classify(row)? {
					Read::Placed(system) => systems.push(system),
					Read::Missing => missing += 1,
					Read::Outside => outside += 1,
					Read::InvalidKey => invalid += 1,
				}
			}
			resting += self.rest_after(read).await;
		}
		let read = systems.len();
		let duplicates = dedupe(&mut systems);
		for system in &systems {
			unscanned += u64::from(system.unscanned());
		}
		let mut pyramid = Pyramid::new(AgeEdges::new(midnight)?);
		pyramid.leaf_cap = self.options.leaf_cap;
		let sample = Sample::measure(codec, &pyramid, &systems)?;
		let existing = stored::bytes(&mut self.db).await?;
		#[expect(clippy::cast_precision_loss, reason = "approximate projections")]
		let report = {
			let fraction = if blocks == 0 {
				0.
			} else {
				read_blocks as f64 / blocks as f64
			};
			let seconds = reading.as_secs_f64();
			let rate = (seconds > 0.).then(|| (read_blocks * block_size) as f64 / seconds);
			let projected_rows = (fraction > 0.).then(|| rows as f64 / fraction);
			let projected_systems = (fraction > 0.).then(|| systems.len() as f64 / fraction);
			let mut report = json!({
				"dry_run": true,"format":codec.number,"without_coordinates":missing, "interrupted": self.stopped(), "heap_blocks": blocks, "block_size": block_size,
				"heap_bytes": blocks * block_size, "ranges": self.ranges, "range_blocks": range_blocks, "reduced_range_blocks": ranges.reduced(),
				"blocks_read": read_blocks, "bytes_read": read_blocks * block_size, "read_seconds": seconds,
				"elapsed_seconds": started.elapsed().as_secs_f64(),
				"read_bytes_per_second": rate, "rows_per_second": (seconds > 0.).then(|| rows as f64 / seconds),
				"rows": rows, "placed": read, "duplicates": duplicates, "outside": outside,
				"invalid_keys": invalid,
				"projected_rows": projected_rows, "projected_systems": projected_systems,
				"projected_scan_seconds": (fraction > 0.).then(|| (reading + resting).as_secs_f64() / fraction),
				"note":"Sample density, memory and database/WAL overhead vary. Budget headroom before building."
			});
			if let Some(check) = codec.unscanned_check() {
				report["unscanned_check"] = json!(check_name(check));
				report["unscanned"] = json!(unscanned);
			}
			if fraction > 0. || blocks == 0 {
				sample.project(
					&mut report,
					codec,
					&systems,
					Budget {
						scale: if blocks == 0 { 1. } else { 1. / fraction },
						read,
						range_bytes: range_blocks * block_size,
						existing: u64::try_from(existing)?,
						reserve: self.reserve,
					},
				);
			}
			report
		};
		Ok(Outcome {
			complete: !self.stopped(),
			report,
		})
	}
}
