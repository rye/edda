//! Owned staging and immutable publication. No source parsing or SQL mutation.
use crate::acquisition;
use anyhow::{Result, ensure};
use std::{
	fs::{self, File},
	path::{Path, PathBuf},
};
use uuid::Uuid;

fn create_private_dir(path: &Path) -> std::io::Result<()> {
	#[cfg(unix)]
	{
		use std::os::unix::fs::DirBuilderExt;
		fs::DirBuilder::new().mode(0o700).create(path)
	}
	#[cfg(not(unix))]
	{
		fs::create_dir(path)
	}
}
/// The directory that `output` goes into.
pub(crate) fn parent(output: &Path) -> &Path {
	output
		.parent()
		.filter(|parent| !parent.as_os_str().is_empty())
		.unwrap_or(Path::new("."))
}
/// A directory that is removed on drop unless it was published.
pub(crate) struct Staging {
	pub(crate) path: PathBuf,
	published: bool,
}
impl Staging {
	pub(crate) fn create(path: PathBuf) -> Result<Self> {
		// Acquire ownership only after CREATE succeeds. Never delete a caller's
		// preexisting directory when explicit staging creation is refused.
		create_private_dir(&path)?;
		Ok(Self {
			path,
			published: false,
		})
	}
	/// Creates `path`, or else a hidden directory beside `output`.
	pub(crate) fn beside(output: &Path, path: Option<PathBuf>, kind: &str) -> Result<Self> {
		let parent = parent(output);
		fs::create_dir_all(parent)?;
		let path =
			path.unwrap_or_else(|| parent.join(format!(".edd-{kind}-{}.tmp", Uuid::new_v4())));
		if let Some(parent) = path.parent() {
			fs::create_dir_all(parent)?;
		}
		Self::create(path)
	}
	/// Moves the directory to `target`, which must not exist.
	pub(crate) fn publish(&mut self, target: &Path) -> std::io::Result<()> {
		publish_new(&self.path, target)?;
		self.published = true;
		Ok(())
	}
}
impl Drop for Staging {
	fn drop(&mut self) {
		if !self.published {
			let _ = fs::remove_dir_all(&self.path);
		}
	}
}

pub(crate) struct PreparedExtract {
	pub(crate) stage: Staging,
	pub(crate) output: PathBuf,
	pub(crate) scanned: u64,
	pub(crate) selected: u64,
	pub(crate) bodies: u64,
}
impl PreparedExtract {
	pub(crate) fn publish(
		mut self,
		guard: Option<&edd_ingestion::AcquisitionReservation>,
	) -> Result<()> {
		acquisition::check(guard)?;
		ensure!(
			edd_files::entry_absent(&self.output)?,
			"the output directory was created by another program in the meantime; it is not overwritten"
		);
		self.stage.publish(&self.output)?;
		#[cfg(unix)]
		File::open(parent(&self.output))?.sync_all()?;
		eprintln!(
			"Extract written to {}: {} of {} systems, with {} bodies. It is partial, since the source does not know everything.",
			self.output.display(),
			self.selected,
			self.scanned,
			self.bodies
		);
		Ok(())
	}
}
fn publish_new(source: &Path, target: &Path) -> std::io::Result<()> {
	#[cfg(unix)]
	{
		edd_files::publish_new(source, target)
	}
	#[cfg(not(unix))]
	{
		fs::rename(source, target)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_an_unpublished_staging_directory_is_removed() {
		let root = std::env::temp_dir().join(format!("edd-staging-{}", Uuid::new_v4()));
		fs::create_dir(&root).unwrap();
		let (path, target) = (root.join("stage"), root.join("output"));

		let abandoned = Staging::create(path.clone()).unwrap();
		fs::write(path.join("partial"), b"1").unwrap();
		drop(abandoned);
		assert!(!path.exists());

		let mut refused = Staging::create(path.clone()).unwrap();
		fs::create_dir(&target).unwrap();
		fs::write(target.join("other"), b"2").unwrap();
		assert!(refused.publish(&target).is_err());
		drop(refused);
		assert!(!path.exists());
		assert_eq!(fs::read(target.join("other")).unwrap(), b"2");
		fs::remove_dir_all(&target).unwrap();

		let mut published = Staging::create(path.clone()).unwrap();
		fs::write(path.join("whole"), b"3").unwrap();
		published.publish(&target).unwrap();
		// A new directory at the old path belongs to someone else.
		fs::create_dir(&path).unwrap();
		drop(published);
		assert!(path.exists());
		assert_eq!(fs::read(target.join("whole")).unwrap(), b"3");
		fs::remove_dir_all(root).unwrap();
	}
}
