//! Reads the JSON files that an operator names on the command line.
use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;
use std::{fs::File, io::Read, path::Path};

/// Reads a JSON file of at most 16 KiB.
///
/// # Errors
///
/// Returns an error for the same reasons as [`read_up_to`].
pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
	read_up_to(path, 16)
}
/// Reads a JSON file of at most `max_kib` KiB.
///
/// # Errors
///
/// Returns an error if the file cannot be read, is too large or has the wrong content. The
/// message names the file.
pub(crate) fn read_up_to<T: DeserializeOwned>(path: &Path, max_kib: u32) -> Result<T> {
	let max = u64::from(max_kib) * 1024;
	let mut bytes = Vec::new();
	File::open(path)
		.and_then(|file| file.take(max + 1).read_to_end(&mut bytes))
		.with_context(|| format!("cannot read {}", path.display()))?;
	ensure!(
		bytes.len() as u64 <= max,
		"{} is larger than {max_kib} KiB",
		path.display()
	);
	serde_json::from_slice(&bytes)
		.with_context(|| format!("{} does not have the expected content", path.display()))
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::Value;

	#[test]
	fn errors_name_the_file() -> Result<()> {
		let path = std::env::temp_dir().join(format!("edd-operator-{}.json", uuid::Uuid::new_v4()));
		let error = |path| format!("{:#}", read_up_to::<Value>(path, 1).unwrap_err());
		assert!(error(&path).starts_with(&format!("cannot read {}: ", path.display())));
		std::fs::write(&path, format!("{:1024}", 7))?;
		assert_eq!(read_up_to::<Value>(&path, 1)?, 7);
		std::fs::write(&path, format!("{:1025}", 7))?;
		assert_eq!(
			error(&path),
			format!("{} is larger than 1 KiB", path.display())
		);
		std::fs::write(&path, "{")?;
		assert!(error(&path).contains("does not have the expected content"));
		std::fs::remove_file(path)?;
		Ok(())
	}
}
