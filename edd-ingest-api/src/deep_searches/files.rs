//! The files of the searches that are kept, one for each. Only this process uses them,
//! and only the user that it runs as can read them.
use super::book::Kept;
use crate::legacy::{atomic_write, sync_dir};
use anyhow::{Context, Result, ensure};
use std::{
	fs::{self, File, OpenOptions},
	io::{ErrorKind, Read},
	path::{Path, PathBuf},
};
use uuid::Uuid;

/// Files that are read when the API starts. There are never nearly as many.
const MOST_FILES: usize = 1000;
/// Bytes of one file, which has the results and what was asked.
const MOST_BYTES: u64 = 4 * 1024 * 1024;

pub(super) struct Files {
	directory: PathBuf,
	/// Held as long as this process may write here.
	_lock: File,
}

impl Files {
	/// Also reads what an earlier process kept, and says how many files it can't read.
	/// Those stay where they are.
	pub(super) fn open(directory: PathBuf) -> Result<(Self, Vec<Kept>, usize)> {
		let mut create = fs::DirBuilder::new();
		create.recursive(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::DirBuilderExt;
			create.mode(0o700);
		}
		create
			.create(&directory)
			.context("create the directory of deep searches")?;
		let info = directory.symlink_metadata()?;
		ensure!(info.is_dir(), "deep searches need a dedicated directory");
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			ensure!(
				info.permissions().mode() & 0o777 == 0o700,
				"deep searches need a private directory (0700)"
			);
		}
		// A mistaken path must never claim an existing store or change its permissions.
		let lock_path = directory.join("deep-searches.lock");
		match lock_path.symlink_metadata() {
			Ok(meta) => ensure!(meta.is_file(), "invalid deep search lock file"),
			Err(e) if e.kind() == ErrorKind::NotFound => ensure!(
				fs::read_dir(&directory)?.next().is_none(),
				"deep searches need an empty directory on first use"
			),
			Err(e) => return Err(e.into()),
		}
		let mut options = OpenOptions::new();
		options.read(true).write(true).create(true).truncate(false);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.mode(0o600);
		}
		let lock = options.open(lock_path)?;
		lock.try_lock()
			.context("another process uses the directory of deep searches")?;
		let (mut kept, mut unreadable) = (Vec::new(), 0);
		for (index, entry) in fs::read_dir(&directory)?.enumerate() {
			ensure!(
				index < MOST_FILES,
				"the directory of deep searches has too many files"
			);
			let entry = entry?;
			if !entry.file_type()?.is_file() {
				continue;
			}
			let name = entry.file_name();
			let Some(name) = name.to_str() else {
				continue;
			};
			if let Some(id) = name.strip_suffix(".json") {
				match read(&entry.path()) {
					Ok(one) if one.is_from(id) => kept.push(one),
					_ => unreadable += 1,
				}
			} else if let Some(stem) = name.strip_prefix('.').and_then(|s| s.strip_suffix(".tmp"))
				&& Uuid::parse_str(stem).is_ok_and(|id| id.to_string() == stem)
			{
				// Only interrupted writes in the format used by legacy::atomic_write.
				fs::remove_file(entry.path())?;
			}
		}
		let files = Self {
			directory,
			_lock: lock,
		};
		Ok((files, kept, unreadable))
	}

	fn path(&self, id: &str) -> PathBuf {
		self.directory.join(format!("{id}.json"))
	}

	pub(super) fn save(&self, kept: &Kept) -> Result<()> {
		atomic_write(&self.path(&kept.id), &serde_json::to_vec(kept)?)
	}

	pub(super) fn remove(&self, id: &str) -> Result<()> {
		match fs::remove_file(self.path(id)) {
			Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
			_ => sync_dir(&self.directory),
		}
	}
}

fn read(path: &Path) -> Result<Kept> {
	let mut bytes = Vec::new();
	File::open(path)?
		.take(MOST_BYTES + 1)
		.read_to_end(&mut bytes)?;
	ensure!(bytes.len() as u64 <= MOST_BYTES, "too large");
	Ok(serde_json::from_slice(&bytes)?)
}
