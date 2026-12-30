//! How much room the galaxy data may take, and whether there is some left.
//!
//! Programs that store galaxy data check this before they go on. When there is no room,
//! they stop with a [`ResourceStop`] and keep what they have.
//!
//! The limit is in the file [`CONFIG_FILE`] of the *root*. That is the directory in which
//! the galaxy programs keep their files, such as downloads and the *spool*, the queue of
//! EDDN messages. The limit has one of two forms:
//!
//! - A *ceiling*: the total number of bytes that the galaxy data may take. The caller
//!   measures the total and asks [`StorageLimit::admits`].
//! - A *disk floor*: the free bytes that must stay on the disks, however much the data
//!   takes. [`StorageLimit::check_floor`] measures them itself.
//!
//! A caller that does not know the form does both. The one that does not apply lets
//! everything pass.
//!
//! ```no_run
//! use edd_galaxy::storage_limit::{ResourceStop, StorageLimit};
//! use std::path::Path;
//!
//! /// Stops if there is no room for more. The data takes `total` bytes now.
//! fn check_room(root: &Path, total: u64) -> anyhow::Result<()> {
//!     let limit = StorageLimit::load(root)?;
//!     // A disk that can't be measured counts as full here.
//!     limit.check_floor(root)?;
//!     if !limit.admits(total) {
//!         return Err(ResourceStop::new(format!("{total} bytes are over the ceiling")).into());
//!     }
//!     Ok(())
//! }
//! ```
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
	fs,
	path::{Path, PathBuf},
};

/// The name of the file with the limit, in the root of the galaxy programs.
///
/// `edd-galaxy-sync` keeps more settings in the same file. [`StorageLimit::load`] ignores
/// them.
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

/// The limit for the galaxy data: either a ceiling or a disk floor.
///
/// [`Default`] has the ceiling [`OVERALL_CEILING_BYTES`]. [`load`](Self::load) reads the
/// limit from a file and checks it. For one that is put together by hand, call
/// [`validate`](Self::validate).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageLimit {
	/// The most bytes that the galaxy data may take, or `None` if there is a disk floor
	/// instead.
	///
	/// A file without this field means [`OVERALL_CEILING_BYTES`]. For a disk floor it
	/// must be null.
	#[serde(default = "default_ceiling", skip_serializing_if = "is_default")]
	pub ceiling_bytes: Option<u64>,
	/// The free space that must stay, or `None` if there is a ceiling instead.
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
	/// Reads the limit from the directory `root`, or gives the default one if there is no
	/// file for it.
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

	/// The form of the limit in words, for reports: `ceiling` or `disk-floor-only`.
	#[must_use]
	pub fn mode(&self) -> &'static str {
		if self.ceiling_bytes.is_some() {
			"ceiling"
		} else {
			"disk-floor-only"
		}
	}

	/// Whether the galaxy data may take `total` bytes.
	///
	/// All programs that share a limit must count the same. `edd-galaxy-sync` adds up the
	/// files in the root and in other directories that an operator named, what a download
	/// still needs, the tables and indexes in the database, and a margin.
	///
	/// Without a ceiling this is always true, and only [`check_floor`](Self::check_floor)
	/// protects the disk.
	#[must_use]
	pub fn admits(&self, total: u64) -> bool {
		self.ceiling_bytes.is_none_or(|ceiling| total <= ceiling)
	}

	/// Checks that both disks have enough free space, if there is a disk floor.
	///
	/// `root` is the directory of the galaxy programs. Without a floor this does nothing.
	///
	/// # Errors
	/// Returns [`ResourceStop`] if a disk lacks free space. Unlike [`check_space`], it
	/// returns the same if a disk can't be measured. The cause of the error says which of
	/// the two it was.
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

/// How much free space must stay on the disks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskFloor {
	/// A directory on the disk of the database, as an absolute path.
	///
	/// The disk of the root is checked too. It can be the same one.
	pub database_volume: PathBuf,
	/// How many bytes must stay free on each of the two disks. It is more than 0.
	pub reserve_bytes: u64,
}

/// Checks that a volume has at least `reserve` bytes free.
///
/// # Errors
/// Returns [`ResourceStop`] if free space is below the reserve, and another error if it
/// can't be measured. [`StorageLimit::check_floor`] returns [`ResourceStop`] for both.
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
