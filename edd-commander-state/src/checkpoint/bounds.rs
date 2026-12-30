use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// How large a [`Checkpoint`](crate::Checkpoint) may be when it is saved or loaded.
///
/// Nothing is dropped to stay within the limits. If the state is larger,
/// [`encode`](crate::Checkpoint::encode) and [`decode`](crate::Checkpoint::decode) return
/// an error. The state in memory does not change then, and can be read on. The caller
/// chooses the values, and [`validate`](Self::validate) says which are possible.
///
/// The exploration keeps every system that it learned something about. So for a commander
/// who explores a lot, `encode` can fail at some point, and then for each later record
/// too. Whoever needs only the materials can avoid that with
/// [`keep_only_materials`](crate::Checkpoint::keep_only_materials).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointBounds {
	/// The largest saved form, in bytes: 1024 to 1,048,576.
	pub max_bytes: u32,
	/// The most different materials in each
	/// [`MaterialCategory`](crate::MaterialCategory): 1 to 1024.
	pub max_material_items_per_category: u32,
	/// The longest name of a material, in bytes: 1 to 256.
	pub max_material_name_bytes: u32,
	/// The most systems in [`Situation::exploration`](crate::Situation::exploration): 1
	/// to 4096.
	pub max_exploration_systems: u32,
	/// The most bodies in each of those systems: 1 to 1024.
	pub max_exploration_bodies_per_system: u32,
	/// The most different codes in [`Progress::warnings`](crate::Progress::warnings): 1
	/// to 64.
	pub max_warning_codes: u32,
}

impl CheckpointBounds {
	/// Checks that each limit is in the range that its field names.
	///
	/// [`encode`](crate::Checkpoint::encode) and [`decode`](crate::Checkpoint::decode) do
	/// it, too.
	///
	/// # Errors
	///
	/// Returns an error if a limit is out of its range.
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
