use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointBounds {
	pub max_bytes: u32,
	pub max_material_items_per_category: u32,
	pub max_material_name_bytes: u32,
	pub max_exploration_systems: u32,
	pub max_exploration_bodies_per_system: u32,
	pub max_warning_codes: u32,
}

impl CheckpointBounds {
	/// Checks the limits against the supported ranges.
	///
	/// # Errors
	///
	/// Returns an error if a checkpoint policy limit is zero or outside its supported range.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			(1024..=1_048_576).contains(&self.max_bytes)
				&& (1..=1024).contains(&self.max_material_items_per_category)
				&& (1..=256).contains(&self.max_material_name_bytes)
				&& (1..=4096).contains(&self.max_exploration_systems)
				&& (1..=1024).contains(&self.max_exploration_bodies_per_system)
				&& (1..=64).contains(&self.max_warning_codes),
			"invalid finite normalized checkpoint bounds"
		);
		Ok(())
	}
}
