//! Validate the stored candidate while the builder holds its session lock.
//! Keep the visibility change and snapshot switch in one short transaction.
use super::{
	builder::Builder,
	state::{Phase, State},
};
use crate::database::{tiles as stored, tiles::StoredTile};
use anyhow::{Context, Result, ensure};
use edd_galaxy::{
	explorer::{self, Decoded, Encoded, FORMAT, Kind, TileCounts, TileId, decompress, v2, v3},
	storage_limit::check_space,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, ops::ControlFlow, sync::atomic::Ordering};

/// Hash the exact output in primary-key order per partition and for levels 0–5.
/// The payload includes the key, kind and count, verified again on readback.
pub(super) fn fingerprint(tiles: &mut [Encoded]) -> [u8; 32] {
	tiles.sort_unstable_by_key(|t| t.id);
	let mut digest = Sha256::new();
	for tile in tiles {
		digest.update(&tile.payload);
	}
	digest.finalize().into()
}

fn validate<C>(tile: &Decoded<C>, id: TileId, systems: u64, kind: i16) -> Result<()> {
	let expected = match tile {
		Decoded::Leaf { .. } => Kind::Leaf,
		Decoded::Aggregate { .. } => Kind::Aggregate,
	};
	ensure!(
		tile.id() == id && tile.systems() == systems && expected.code() == kind,
		"stored tile header mismatch at {id:?}"
	);
	Ok(())
}

impl Builder<'_> {
	async fn verify_tiles(&mut self, state: &State) -> Result<()> {
		ensure!(
			state.next_block == state.end_block
				&& state.rows
					== state.systems()
						+ state.duplicates
						+ state.without_coordinates
						+ state.outside
						+ state.invalid_keys,
			"scan totals do not match the candidate"
		);
		let mut hashes = BTreeMap::<Option<u16>, Sha256>::new();
		let mut counts = TileCounts::default();
		let (mut root, mut leaves, mut bytes) = (None, 0u64, 0u64);
		let stop = self.stop;
		let format = state.codec.number;
		stored::each(&mut self.db, state.generation, |tile| {
			if stop.load(Ordering::Relaxed) {
				return Ok(ControlFlow::Break(()));
			}
			let StoredTile {
				id,
				systems,
				kind,
				payload,
			} = tile;
			let raw = decompress(payload)?;
			match format {
				FORMAT => validate(&explorer::decode(&raw)?, id, systems, kind)?,
				v2::FORMAT => validate(&v2::decode(&raw)?, id, systems, kind)?,
				_ => validate(&v3::decode(&raw)?, id, systems, kind)?,
			}
			hashes.entry(id.partition()).or_default().update(payload);
			bytes += payload.len() as u64;
			if id == TileId::ROOT {
				root = Some(systems);
			}
			if kind == Kind::Leaf.code() {
				counts.leaf += 1;
				leaves = leaves.checked_add(systems).context("leaf count overflow")?;
			} else {
				counts.aggregate += 1;
			}
			Ok(ControlFlow::Continue(()))
		})
		.await?;
		if self.stopped() {
			return Ok(());
		}
		ensure!(
			root == Some(state.systems())
				&& leaves == state.systems()
				&& bytes == state.payload_bytes()
				&& counts == state.tiles(),
			"candidate totals mismatch"
		);
		let mut check = |key, expected: [u8; 32]| -> Result<()> {
			let digest = hashes.remove(&key).context("missing tile group")?;
			ensure!(
				<[u8; 32]>::from(digest.finalize()) == expected,
				"stored payloads differ from build"
			);
			Ok(())
		};
		check(None, state.top_digest)?;
		for (&partition, p) in &state.partitions {
			if p.written {
				check(Some(partition), p.tile_digest)?;
			}
		}
		ensure!(hashes.is_empty(), "unexpected tile group");
		Ok(())
	}

	pub(super) async fn publish(&mut self, state: &mut State) -> Result<()> {
		ensure!(
			state.codec.number == FORMAT
				|| (self.options.confirm_compatible_reader
					&& self.options.publish_generation == Some(state.generation)),
			"compatible reader confirmation required"
		);
		self.verify_tiles(state).await?;
		if self.stopped() {
			return Ok(());
		}
		let manifest = state.stored_manifest()?;
		let coverage = self.coverage(state).await?;
		ensure!(
			coverage["systems"] == state.systems()
				&& coverage["age_edges"] == manifest["age_edges"],
			"coverage does not match manifest"
		);
		if self.stopped() {
			return Ok(());
		}
		if let Some(volume) = self.volume {
			check_space(volume, self.reserve)?;
		}
		let completed = stored::publish(
			&mut self.db,
			&state.stored(),
			&state.codec.binding(state.leaf_cap),
			&manifest,
			&coverage,
		)
		.await?;
		eprintln!(
			"{}",
			json!({"event":"explorer_generation_published","generation":state.generation.to_string()})
		);
		state.completed_at = Some(completed);
		state.phase = Phase::Prune;
		self.save(state)
	}

	pub(super) async fn prune(&mut self, state: &mut State) -> Result<()> {
		for generation in stored::obsolete(&mut self.db, state.generation).await? {
			if !self.delete_generation(generation).await? {
				return Ok(());
			}
		}
		self.clear_scratch()?;
		state.phase = Phase::Done;
		self.save(state)
	}
}
