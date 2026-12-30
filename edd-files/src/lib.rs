//! Moves a finished file or directory to its place without ever replacing something
//! there.
//!
//! A program that writes a file slowly can be interrupted, and two programs can write the
//! same file at the same time. The safe way is to write under a temporary name first, and
//! to rename when all is written. An ordinary rename replaces a file that is already
//! there. [`publish_new`] fails instead. The collector, the archives, the extracts and the
//! backups use it.
//!
//! 1. Write the content under a temporary name in the directory where it is to be, or at
//!    least on the same file system.
//! 2. Sync the file, so that it survives a power failure.
//! 3. Call [`publish_new`].
//! 4. Sync the directory, for the same reason. This crate does not sync anything.
//!
//! ```
//! # #[cfg(any(target_os = "macos", target_os = "linux"))] {
//! use std::{env, fs, process};
//!
//! let directory = env::temp_dir().join(format!("edd-files-example-{}", process::id()));
//! fs::create_dir(&directory)?;
//! let draft = directory.join("report.partial");
//! let report = directory.join("report.txt");
//!
//! fs::write(&draft, "first")?;
//! fs::File::open(&draft)?.sync_all()?;
//! edd_files::publish_new(&draft, &report)?;
//! fs::File::open(&directory)?.sync_all()?;
//!
//! fs::write(&draft, "second")?;
//! assert!(edd_files::publish_new(&draft, &report).is_err());
//! assert_eq!(fs::read_to_string(&report)?, "first");
//! assert_eq!(fs::read_to_string(&draft)?, "second");
//! # fs::remove_dir_all(&directory)?;
//! # }
//! # Ok::<(), std::io::Error>(())
//! ```
use std::{fs, io, path::Path};

/// Whether there is nothing at a path, not even a symbolic link that leads nowhere.
///
/// Use it to report a problem early, before the work of writing a file. Something can
/// still appear afterwards, so rely on [`publish_new`] and not on this.
///
/// # Errors
/// Returns an error if the file system can't tell, for example because a directory on the
/// way is not readable.
pub fn entry_absent(path: &Path) -> io::Result<bool> {
	match fs::symlink_metadata(path) {
		Ok(_) => Ok(false),
		Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
		Err(error) => Err(error),
	}
}

/// Renames a file or directory, unless there is already something at `target`.
///
/// It happens in one step: others see either nothing at `target` or the whole content. An
/// empty directory or a symbolic link that leads nowhere counts as something too. Neither
/// the content nor the directory is synced to the disk.
///
/// # Errors
/// Returns an error and leaves both paths as they were, for example if
///
/// - there is something at `target`: the kind is
///   [`AlreadyExists`](io::ErrorKind::AlreadyExists),
/// - the paths are on different file systems,
/// - the file system can't rename in this way,
/// - the program does not run on macOS or Linux: the kind is
///   [`Unsupported`](io::ErrorKind::Unsupported).
///
/// Don't use an ordinary rename or a copy instead then, because they can replace a file.
pub fn publish_new(source: &Path, target: &Path) -> io::Result<()> {
	#[cfg(any(target_os = "macos", target_os = "linux"))]
	{
		use std::{ffi::CString, os::unix::ffi::OsStrExt};
		let source = CString::new(source.as_os_str().as_bytes()).map_err(|_nul| {
			io::Error::new(
				io::ErrorKind::InvalidInput,
				"publication source contains NUL",
			)
		})?;
		let target = CString::new(target.as_os_str().as_bytes()).map_err(|_nul| {
			io::Error::new(
				io::ErrorKind::InvalidInput,
				"publication target contains NUL",
			)
		})?;
		#[cfg(target_os = "macos")]
		// SAFETY: Both NUL-terminated strings remain alive for this call. The
		// kernel retains neither pointer. Exclusive flags forbid replacement.
		let result =
			unsafe { libc::renamex_np(source.as_ptr(), target.as_ptr(), libc::RENAME_EXCL) };
		#[cfg(target_os = "linux")]
		// SAFETY: as above.
		let result = unsafe {
			libc::syscall(
				libc::SYS_renameat2,
				libc::AT_FDCWD,
				source.as_ptr(),
				libc::AT_FDCWD,
				target.as_ptr(),
				libc::RENAME_NOREPLACE,
			)
		};
		if result == 0 {
			Ok(())
		} else {
			Err(io::Error::last_os_error())
		}
	}
	#[cfg(not(any(target_os = "macos", target_os = "linux")))]
	{
		let _ = (source, target);
		Err(io::Error::new(
			io::ErrorKind::Unsupported,
			"atomic exclusive publication is not implemented on this platform",
		))
	}
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
	use super::*;
	struct Owned(std::path::PathBuf);
	impl Drop for Owned {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}
	#[test]
	fn existing_entries_and_a_target_created_after_check_are_never_replaced() {
		let root =
			std::env::temp_dir().join(format!("edd-exclusive-publish-{}", uuid::Uuid::new_v4()));
		fs::create_dir(&root).unwrap();
		let _owned = Owned(root.clone());
		let source = root.join("source");
		fs::create_dir(&source).unwrap();
		fs::write(source.join("marker"), b"source").unwrap();
		let target = root.join("target");
		assert!(entry_absent(&target).unwrap());
		fs::create_dir(&target).unwrap();
		assert!(publish_new(&source, &target).is_err());
		assert!(source.join("marker").exists() && !target.join("marker").exists());
		let file = root.join("file");
		fs::write(&file, b"retained").unwrap();
		assert!(publish_new(&source, &file).is_err());
		assert_eq!(fs::read(file).unwrap(), b"retained");
		let link = root.join("dangling");
		std::os::unix::fs::symlink(root.join("missing"), &link).unwrap();
		assert!(!entry_absent(&link).unwrap());
		assert!(publish_new(&source, &link).is_err());
		assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
		let fresh = root.join("fresh");
		publish_new(&source, &fresh).unwrap();
		assert!(!source.exists() && fresh.join("marker").exists());
	}
}
