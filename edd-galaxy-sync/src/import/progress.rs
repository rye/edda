use crate::{contribution, spansh_chain};
use anyhow::{Result, ensure};
use edd_eddn::storage::load;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The checkpoint of an import.
#[derive(Clone, Serialize, Deserialize, Default)]
pub(crate) struct Progress {
	#[serde(default)]
	pub(crate) scope_hash: String,
	#[serde(default)]
	pub(crate) selected: u64,
	#[serde(default)]
	pub(crate) deferred: u64,
	#[serde(default)]
	pub(crate) outside: u64,
	/// Records that cannot be read, or whose data the database refuses.
	#[serde(default)]
	pub(crate) implausible: u64,
	/// Archive records of a kind that the file is not for, which a writer cannot
	/// store. The archive files a message by its event, whatever its schema.
	#[serde(default)]
	pub(crate) foreign: u64,
	#[serde(default)]
	pub(crate) skipped_future_patches: u64,
	#[serde(default)]
	pub(crate) observed_data_cutoff: Option<chrono::DateTime<chrono::Utc>>,
	#[serde(default)]
	pub(crate) observation_scan_start: Option<u64>,
	#[serde(default)]
	pub(crate) month_observations: Option<spansh_chain::MonthObservations>,
	#[serde(default)]
	pub(crate) dropped_older_fields: u64,
	#[serde(default)]
	pub(crate) skipped_identical: u64,
	pub(crate) ordinal: u64,
	pub(crate) complete: bool,
	/// Another program merged the dump, so its observations are not measured.
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub(crate) merged_elsewhere: bool,
	/// What a rolling dump has added up to `ordinal`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) contribution: Option<contribution::Measurement>,
}

impl Progress {
	pub(crate) fn load(path: &Path, scope_hash: &str) -> Result<Self> {
		let mut progress: Self = if path.try_exists()? {
			load(path)?
		} else {
			Self::default()
		};
		if progress.scope_hash.is_empty() && progress.ordinal == 0 {
			progress.scope_hash = scope_hash.into();
		}
		ensure!(
			progress.scope_hash == scope_hash,
			"scope changed; checkpoint cannot resume"
		);
		Ok(progress)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::scope::Scope;
	use edd_eddn::storage::atomic;
	use std::fs;

	#[test]
	fn checkpoints_refuse_cross_scope_resume() -> Result<()> {
		let root = tempfile::tempdir()?;
		let (old, typed) = (Scope::ALL.id(), Scope::ALL.intake());
		for (saved, other) in [(&old, &typed), (&typed, &old)] {
			let path = root.path().join(format!("artifact-{saved}.json"));
			let other_path = root.path().join(format!("artifact-{other}.json"));
			let progress = Progress {
				scope_hash: saved.clone(),
				ordinal: 42,
				..Progress::default()
			};
			atomic(&path, &progress)?;
			assert_eq!(Progress::load(&path, saved)?.ordinal, 42);
			assert_eq!(Progress::load(&other_path, other)?.ordinal, 0);
			assert_eq!(
				Progress::load(&path, other).err().unwrap().to_string(),
				"scope changed; checkpoint cannot resume"
			);
			fs::remove_file(path)?;
		}
		Ok(())
	}
}
