//! The phases that encode tiles and insert them.
use super::{
	builder::Builder,
	nodes::NodeCounts,
	publication,
	scratch::{self, partition_file, read_records},
	state::{Phase, State},
};
use crate::database::tiles as stored;
use anyhow::Result;
use edd_galaxy::{
	explorer::{self, Encoded, Pyramid, TileCounts, TileId},
	storage_limit::check_space,
};
use serde_json::json;
use std::sync::atomic::Ordering;

const WRITE_BATCH_TILES: usize = 256;
pub(super) const WRITE_BATCH_BYTES: usize = 16 << 20;

impl Builder<'_> {
	/// Inserts tiles in bounded transactions. Returns false if stopped first.
	async fn write_tiles(&mut self, generation: i64, tiles: &[Encoded]) -> Result<bool> {
		let mut rest = tiles;
		while !rest.is_empty() {
			if self.stopped() {
				return Ok(false);
			}
			let mut take = 0;
			let mut bytes = 0;
			while take < rest.len()
				&& take < WRITE_BATCH_TILES
				&& (take == 0 || bytes + rest[take].payload.len() <= WRITE_BATCH_BYTES)
			{
				bytes += rest[take].payload.len();
				take += 1;
			}
			if let Some(volume) = self.volume {
				check_space(volume, self.reserve.saturating_add(bytes as u64 * 3))?;
			}
			let (batch, tail) = rest.split_at(take);
			rest = tail;
			stored::save(&mut self.db, generation, batch).await?;
			self.batches += 1;
			if self
				.options
				.stop_after_batches
				.is_some_and(|limit| self.batches >= limit)
			{
				self.stop.store(true, Ordering::Relaxed);
			}
			self.delay().await;
		}
		Ok(true)
	}
	pub(super) fn counted(tiles: &[Encoded]) -> (TileCounts, u64) {
		let mut counts = TileCounts::default();
		for tile in tiles {
			match tile.kind {
				explorer::Kind::Aggregate => counts.aggregate += 1,
				explorer::Kind::Leaf => counts.leaf += 1,
			}
		}
		(
			counts,
			tiles.iter().map(|tile| tile.payload.len() as u64).sum(),
		)
	}
	pub(super) async fn partitions(&mut self, state: &mut State, pyramid: &Pyramid) -> Result<()> {
		let roots = NodeCounts::new(state).roots(state.leaf_cap);
		let total = roots.len();
		for (done, partition) in roots.into_iter().enumerate() {
			if state.partitions[&partition].written {
				continue;
			}
			if self.stopped() {
				return Ok(());
			}
			let count = state.partitions[&partition].systems.unwrap_or(0);
			let systems = read_records(&partition_file(&self.scratch, "sorted", partition), count)?;
			let mut tiles = Vec::new();
			state.codec.subtree(
				pyramid,
				TileId::of_partition(partition),
				&systems,
				&mut |tile| {
					tiles.push(tile);
					Ok(())
				},
			)?;
			if !self.write_tiles(state.generation, &tiles).await? {
				return Ok(());
			}
			let p = state
				.partitions
				.get_mut(&partition)
				.expect("root partition");
			(p.tiles, p.payload_bytes) = Self::counted(&tiles);
			p.tile_digest = publication::fingerprint(&mut tiles);
			p.written = true;
			self.save(state)?;
			if self.progress.due() {
				eprintln!(
					"{}",
					json!({"event": "explorer_partition_progress", "generation": state.generation.to_string(),
						"done": done + 1, "total": total, "payload_bytes": state.payload_bytes()})
				);
			}
		}
		state.phase = Phase::Top;
		self.save(state)
	}
	pub(super) async fn top(&mut self, state: &mut State, pyramid: &Pyramid) -> Result<()> {
		let mut tiles = Vec::new();
		let counts = NodeCounts::new(state);
		scratch::top_node(
			&self.scratch,
			TileId::ROOT,
			state,
			&counts,
			pyramid,
			&mut tiles,
		)?;
		if counts.get(TileId::ROOT) == 0 {
			// An empty store publishes an empty root leaf, so readers find a root.
			tiles.push(state.codec.leaf(pyramid, TileId::ROOT, &[])?);
		}
		if !self.write_tiles(state.generation, &tiles).await? {
			return Ok(());
		}
		(state.top_tiles, state.top_payload_bytes) = Self::counted(&tiles);
		state.top_digest = publication::fingerprint(&mut tiles);
		state.phase = Phase::Publish;
		self.save(state)
	}
}
