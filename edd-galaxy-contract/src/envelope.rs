//! Physical envelope contract: mutable system metadata stays outside both detail
//! representations. A canonical aggregate assembles it under the same snapshot.
use crate::{
	BodyDetail, MAX_CHUNK_BYTES, StationDetail, SystemDetails, SystemKey, SystemMetadata, VERSION,
	World,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
	collections::BTreeSet,
	io::{self, Write},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailTree {
	pub key: SystemKey,
	pub bodies: Vec<BodyDetail>,
	pub stations: Vec<StationDetail>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackedDetails {
	pub contract: String,
	pub systems: Vec<DetailTree>,
}

impl SystemDetails {
	#[must_use]
	pub fn into_parts(self) -> (SystemMetadata, DetailTree) {
		(
			self.metadata,
			DetailTree {
				key: self.key,
				bodies: self.bodies,
				stations: self.stations,
			},
		)
	}
	/// # Errors
	/// Returns an error if the assembled metadata or detail tree violates the system contract.
	pub fn from_parts(metadata: SystemMetadata, tree: DetailTree) -> Result<Self> {
		let aggregate = Self {
			key: tree.key,
			metadata,
			bodies: tree.bodies,
			stations: tree.stations,
		};
		aggregate.validate()?;
		Ok(aggregate)
	}
}
impl PackedDetails {
	/// # Errors
	/// Returns an error if the envelope version, world, members, trees, or encoded size violate the
	/// packed format.
	pub fn validate(&self, world: World, members: &BTreeSet<SystemKey>) -> Result<usize> {
		ensure!(
			self.contract == VERSION,
			"unsupported packed detail contract"
		);
		ensure!(!self.systems.is_empty(), "empty packed leaf");
		let mut actual = BTreeSet::new();
		for tree in &self.systems {
			ensure!(
				tree.key.world == world && actual.insert(tree.key),
				"duplicate/cross-world packed member"
			);
			// Reuse domain validation without copying the detail trees.
			crate::canonical::validate_tree(&tree.bodies, &tree.stations)?;
		}
		ensure!(&actual == members, "packed membership mismatch");
		encoded_bytes(self, MAX_CHUNK_BYTES)
	}
	pub fn normalize(&mut self) {
		self.systems.sort_by_key(|s| s.key);
		for tree in &mut self.systems {
			tree.bodies.sort_by(|a, b| a.identity.cmp(&b.identity));
			tree.stations.sort_by_key(|s| s.market_id);
		}
	}
}

/// Counts encoded bytes with backpressure, without allocating a second payload.
///
/// # Errors
/// Returns an error if serialization fails or the encoded byte count exceeds `ceiling`.
pub fn encoded_bytes(value: &impl Serialize, ceiling: usize) -> Result<usize> {
	struct Counter {
		bytes: usize,
		ceiling: usize,
	}
	impl Write for Counter {
		fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
			self.bytes = self
				.bytes
				.checked_add(bytes.len())
				.filter(|n| *n <= self.ceiling)
				.ok_or_else(|| io::Error::other("encoded replacement exceeds byte cap"))?;
			Ok(bytes.len())
		}
		fn flush(&mut self) -> io::Result<()> {
			Ok(())
		}
	}
	let mut counter = Counter { bytes: 0, ceiling };
	serde_json::to_writer(&mut counter, value)?;
	Ok(counter.bytes)
}
