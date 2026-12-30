//! Bounded credential input without following the final path component.
use super::{Context, OpenOptions, Path, Read, Result, ensure, fs};

/// Reads the secret with which a collector that is not paired signs in to the server.
///
/// Spaces and line breaks around it are removed. The rest must be 24 to 4,096 visible
/// ASCII characters. Errors contain neither the secret nor the path. The permissions of
/// the file are not checked.
///
/// # Errors
///
/// Returns an error if the file cannot be read, is not a regular file (for example a
/// symbolic link), is larger than 4,096 bytes, changes while it is read, or has other
/// content.
pub fn read_credential_file(path: &Path) -> Result<String> {
	let before = fs::symlink_metadata(path).context("cannot inspect collector credential file")?;
	ensure!(
		before.is_file() && before.len() <= 4096,
		"collector credential must be a bounded regular file"
	);
	let mut options = OpenOptions::new();
	options.read(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
	}
	let mut file = options
		.open(path)
		.context("cannot open collector credential file")?;
	let opened = file
		.metadata()
		.context("cannot inspect opened collector credential file")?;
	ensure!(
		opened.is_file() && opened.len() == before.len(),
		"collector credential changed during open"
	);
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		ensure!(
			opened.dev() == before.dev() && opened.ino() == before.ino(),
			"collector credential identity changed during open"
		);
	}
	let mut bytes = Vec::new();
	(&mut file)
		.take(4097)
		.read_to_end(&mut bytes)
		.context("cannot read collector credential file")?;
	let after = file
		.metadata()
		.context("cannot inspect collector credential after read")?;
	ensure!(
		bytes.len() <= 4096
			&& bytes.len() as u64 == before.len()
			&& after.len() == before.len()
			&& after.modified().ok() == before.modified().ok(),
		"collector credential changed during bounded read"
	);
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		ensure!(
			after.ctime() == before.ctime() && after.ctime_nsec() == before.ctime_nsec(),
			"collector credential changed during bounded read"
		);
	}
	let value = String::from_utf8(bytes).context("invalid collector credential encoding")?;
	let token = value.trim();
	ensure!(
		(24..=4096).contains(&token.len()) && token.bytes().all(|b| b > 32 && b < 127),
		"invalid collector credential"
	);
	Ok(token.to_owned())
}
