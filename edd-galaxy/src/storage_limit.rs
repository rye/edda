use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
	fs,
	path::{Path, PathBuf},
};

pub const CONFIG_FILE: &str = "storage-budget.json";
/// The ceiling where a budget file names none. Files leave it out when it is this
/// number, so another number would change what stored files mean.
pub const OVERALL_CEILING_BYTES: u64 = 236_990_713_146;

/// There is no room for more data. What is stored so far stays, so the work can go on
/// once there is room again.
///
/// Look for it with [`anyhow::Error::is`], which also finds it below added context.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("RESOURCE STOP: {detail}")]
pub struct ResourceStop {
	detail: String,
}

impl ResourceStop {
	/// `detail` says what is full, for a log.
	#[must_use]
	pub fn new(detail: impl Into<String>) -> Self {
		Self {
			detail: detail.into(),
		}
	}
}

#[expect(
	clippy::unnecessary_wraps,
	reason = "Serde requires a default matching the optional ceiling field"
)]
fn default_ceiling() -> Option<u64> {
	Some(OVERALL_CEILING_BYTES)
}

#[expect(
	clippy::ref_option,
	reason = "Serde passes the optional ceiling field by reference"
)]
fn is_default(ceiling: &Option<u64>) -> bool {
	*ceiling == default_ceiling()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageLimit {
	#[serde(default = "default_ceiling", skip_serializing_if = "is_default")]
	pub ceiling_bytes: Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub disk_floor: Option<DiskFloor>,
}

impl Default for StorageLimit {
	fn default() -> Self {
		Self {
			ceiling_bytes: default_ceiling(),
			disk_floor: None,
		}
	}
}

impl StorageLimit {
	/// Reads the limit of a spool, or the default one if it has no file for it.
	///
	/// # Errors
	/// Returns an error if the storage budget cannot be read or validated.
	pub fn load(root: &Path) -> Result<Self> {
		let path = root.join(CONFIG_FILE);
		let limit: Self = match fs::read(&path) {
			Ok(bytes) => serde_json::from_slice(&bytes)
				.with_context(|| format!("parse {}", path.display()))?,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
			Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
		};
		limit.validate()?;
		Ok(limit)
	}

	/// Checks that the limit has either a ceiling or a disk floor.
	///
	/// # Errors
	/// Returns an error if the configured ceiling or floor is invalid.
	pub fn validate(&self) -> Result<()> {
		match (self.ceiling_bytes, &self.disk_floor) {
			(Some(ceiling), None) => ensure!(ceiling > 0, "storage ceiling must be nonzero"),
			(None, Some(floor))
				if floor.reserve_bytes > 0 && floor.database_volume.is_absolute() => {}
			_ => anyhow::bail!(
				"disk-floor-only requires a database volume and a nonzero disk reserve and cannot be combined with a ceiling"
			),
		}
		Ok(())
	}

	#[must_use]
	pub fn mode(&self) -> &'static str {
		if self.ceiling_bytes.is_some() {
			"ceiling"
		} else {
			"disk-floor-only"
		}
	}

	#[must_use]
	pub fn admits(&self, total: u64) -> bool {
		self.ceiling_bytes.is_none_or(|ceiling| total <= ceiling)
	}

	/// Checks that both volumes have enough free space, if there is a disk floor.
	///
	/// # Errors
	/// Returns [`ResourceStop`] if a required volume lacks free space or cannot be measured.
	pub fn check_floor(&self, root: &Path) -> Result<()> {
		if let Some(floor) = &self.disk_floor {
			for path in [root, &floor.database_volume] {
				check_space(path, floor.reserve_bytes)
					.context(ResourceStop::new("disk-floor-only mode (no byte ceiling)"))?;
			}
		}
		Ok(())
	}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskFloor {
	pub database_volume: PathBuf,
	pub reserve_bytes: u64,
}

/// Checks that a volume has at least `reserve` bytes free.
///
/// # Errors
/// Returns [`ResourceStop`] if free space is below the reserve, and another error if it
/// cannot be measured.
pub fn check_space(path: &Path, reserve: u64) -> Result<()> {
	let free = fs2::available_space(path)
		.with_context(|| format!("measure storage {}", path.display()))?;
	ensure!(
		free >= reserve,
		ResourceStop::new(format!(
			"{} has {free} free bytes below reserve {reserve}; durable progress retained",
			path.display()
		))
	);
	Ok(())
}
