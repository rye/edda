//! How many systems each upper tile holds, which decides where subtrees begin.
use super::state::State;
use edd_galaxy::explorer::{PARTITION_LEVEL, TileId};
use std::collections::HashMap;

/// System counts of every node at levels 0 through 6, from partition counts.
pub(super) struct NodeCounts(HashMap<TileId, u64>);

impl NodeCounts {
	pub(super) fn new(state: &State) -> Self {
		let mut counts = HashMap::new();
		for (&partition, p) in &state.partitions {
			let count = p.systems.unwrap_or(0);
			if count == 0 {
				continue;
			}
			let tile = TileId::of_partition(partition);
			for level in 0..=PARTITION_LEVEL {
				let shift = PARTITION_LEVEL - level;
				let id = TileId {
					level,
					x: tile.x >> shift,
					z: tile.z >> shift,
				};
				*counts.entry(id).or_insert(0) += count;
			}
		}
		Self(counts)
	}

	pub(super) fn get(&self, id: TileId) -> u64 {
		self.0.get(&id).copied().unwrap_or(0)
	}

	/// Partitions whose subtree is built on its own: every ancestor above
	/// level 6 holds more than `leaf_cap` systems.
	pub(super) fn roots(&self, leaf_cap: usize) -> Vec<u16> {
		let mut roots: Vec<u16> = self
			.0
			.keys()
			.filter(|id| id.level == PARTITION_LEVEL)
			.filter(|id| {
				(0..PARTITION_LEVEL).all(|level| {
					let shift = PARTITION_LEVEL - level;
					self.get(TileId {
						level,
						x: id.x >> shift,
						z: id.z >> shift,
					}) > leaf_cap as u64
				})
			})
			.filter_map(|id| id.partition())
			.collect();
		roots.sort_unstable();
		roots
	}
}
