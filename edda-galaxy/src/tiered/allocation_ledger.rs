//! Shared bounded ledger reader used by application and maintenance entrypoints.
use super::{Result, ensure, markets};
use std::{fs::File, io::Read, os::unix::fs::MetadataExt, path::Path};

/// # Errors
/// Returns an error if the ledger cannot be read or does not contain admissible allocation
/// evidence.
pub fn load_market_ledger(path: &Path) -> Result<markets::VerifiedCharges> {
	let before = std::fs::symlink_metadata(path)?;
	ensure!(before.is_file(), "market ledger must be a regular file");
	let file = File::open(path)?;
	let opened = file.metadata()?;
	ensure!(
		opened.is_file() && before.dev() == opened.dev() && before.ino() == opened.ino(),
		"market ledger changed while opening"
	);
	decode(file)
}
fn decode(reader: impl Read) -> Result<markets::VerifiedCharges> {
	let mut text = String::new();
	reader.take(65_537).read_to_string(&mut text)?;
	ensure!(text.len() <= 65_536, "market ledger exceeds 64 KiB");
	Ok(serde_json::from_str(&text)?)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn bounded_strict_charge_wire() -> Result<()> {
		let text=br#"{"measured_at":"2026-11-01T00:00:00Z","valid_until":"2026-11-01T00:01:00Z","latest_history_bytes":0,"staging_bytes":0,"backup_bytes":0,"overall_other_bytes":21474836480,"free_bytes":42949672960}"#;
		assert_eq!(decode(&text[..])?.overall_other_bytes, Some(21_474_836_480));
		assert!(decode(&vec![b' '; 65_537][..]).is_err());
		assert!(decode(&b"{\"measured_at\":\"a\",\"measured_at\":\"b\"}"[..]).is_err());
		assert!(decode(&b"{\"unlisted\":true}"[..]).is_err());
		Ok(())
	}
}
