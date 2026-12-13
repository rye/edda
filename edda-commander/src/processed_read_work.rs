//! Per-operation source work, not memory/storage allocation or a new market pool.
use anyhow::{Result, ensure};
use edda_journal_archive::MAX_ARTIFACT_BYTES;
use std::{error::Error, fmt};

pub const PROCESSED_READ_WORK_CONTRACT: &str = "edda-commander-read-work-v1";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessedReadLimit {
	Pages,
	Artifacts,
	EncodedBytes,
}
impl fmt::Display for ProcessedReadLimit {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(match self {
			Self::Pages => "processed read page allowance exhausted",
			Self::Artifacts => "processed read artifact allowance exhausted",
			Self::EncodedBytes => "processed read encoded-byte allowance exhausted",
		})
	}
}
impl Error for ProcessedReadLimit {}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcessedReadUsage {
	pub pages: u32,
	pub artifacts: u32,
	/// Expected artifact length + one overflow sentinel, charged BEFORE reading.
	/// Failed attempts stay charged. This is not measured physical filesystem I/O.
	pub encoded_bytes_upper_bound: u64,
}
/// Construct once per operation and share across every page/selected read.
/// Deliberately not Clone/Copy: retries must not implicitly reset consumed work.
pub struct ProcessedReadBudget {
	max_pages: u32,
	max_artifacts: u32,
	max_encoded_bytes: u64,
	used: ProcessedReadUsage,
}
impl ProcessedReadBudget {
	/// # Errors
	///
	/// Returns an error if the processed read work budgets are outside the supported ranges.
	pub fn new(pages: u32, artifacts: u32, encoded_bytes: u64) -> Result<Self> {
		ensure!(
			(1..=64).contains(&pages)
				&& (1..=256).contains(&artifacts)
				&& (1..=64 * 1024 * 1024).contains(&encoded_bytes),
			"invalid finite processed read work allowance"
		);
		Ok(Self {
			max_pages: pages,
			max_artifacts: artifacts,
			max_encoded_bytes: encoded_bytes,
			used: ProcessedReadUsage::default(),
		})
	}
	#[must_use]
	pub fn usage(&self) -> ProcessedReadUsage {
		self.used
	}
	pub(super) fn page(&mut self) -> Result<()> {
		if self.used.pages >= self.max_pages {
			return Err(ProcessedReadLimit::Pages.into());
		}
		self.used.pages += 1;
		Ok(())
	}
	pub(super) fn artifact(&mut self, expected: u64) -> Result<()> {
		ensure!(
			(1..=MAX_ARTIFACT_BYTES).contains(&expected),
			"invalid processed artifact length"
		);
		if self.used.artifacts >= self.max_artifacts {
			return Err(ProcessedReadLimit::Artifacts.into());
		}
		// Bounded readers can inspect one overflow byte after the admitted length.
		let charge = expected + 1;
		if charge > self.max_encoded_bytes - self.used.encoded_bytes_upper_bound {
			return Err(ProcessedReadLimit::EncodedBytes.into());
		}
		self.used.artifacts += 1;
		self.used.encoded_bytes_upper_bound += charge;
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[cfg(unix)]
	#[test]
	fn artifact_bound_precedes_decode_and_failed_work_stays_charged() -> Result<()> {
		use crate::{StoredRecord, archive::OfflineArchive};
		use edda_journal_protocol::JournalRecord;
		use std::{
			fs,
			io::Write,
			os::unix::fs::{DirBuilderExt, OpenOptionsExt},
		};
		struct Owned(std::path::PathBuf);
		impl Drop for Owned {
			fn drop(&mut self) {
				let _ = fs::remove_dir_all(&self.0);
			}
		}
		let owned =
			Owned(std::env::temp_dir().join(format!("edda-read-work-{}", uuid::Uuid::new_v4())));
		fs::DirBuilder::new().mode(0o700).create(&owned.0)?;
		fs::DirBuilder::new()
			.mode(0o700)
			.create(owned.0.join("records"))?;
		let lock = fs::OpenOptions::new()
			.create_new(true)
			.read(true)
			.write(true)
			.mode(0o600)
			.open(owned.0.join("store.lock"))?;
		let archive = OfflineArchive {
			root: owned.0.clone(),
			lock,
		};
		let mut journal = JournalRecord {
			sequence: 1,
			event_id: String::new(),
			file_id: "owned-read-work".into(),
			byte_offset: 0,
			raw_line:
				"{\"event\":\"Market\",\"timestamp\":\"2026-11-01T00:00:00Z\",\"MarketID\":1}\n"
					.into(),
		};
		journal.event_id = journal.expected_event_id();
		let record = StoredRecord {
			record: journal,
			received_at_unix: 1,
		};
		let exact = serde_json::to_vec(&record)?;
		assert!(exact.len() < 2048);
		let key = "00000000000000000001.json";
		let path = owned.0.join("records").join(key);
		let mut file = fs::OpenOptions::new()
			.create_new(true)
			.write(true)
			.mode(0o600)
			.open(&path)?;
		file.write_all(&exact)?;
		file.sync_all()?;
		let expected = exact.len() as u64;
		let (descriptor, records) = archive.artifact_at_most("legacy", key, expected)?;
		assert_eq!(records, [record]);
		assert_eq!(descriptor.bytes, expected);
		assert_eq!(
			serde_json::to_value(archive.artifact("legacy", key)?.0)?,
			serde_json::to_value(&descriptor)?
		);
		let mut work = ProcessedReadBudget::new(1, 2, 2 * (expected + 1))?;
		work.artifact(expected - 1)?;
		assert!(
			archive
				.artifact_at_most("legacy", key, expected - 1)
				.is_err()
		);
		// Even a failed read consumes the attempt. A grown file is refused by
		// metadata admission before the bounded decoder allocates its contents.
		file.write_all(b" ")?;
		file.sync_all()?;
		work.artifact(expected)?;
		assert!(archive.artifact_at_most("legacy", key, expected).is_err());
		assert_eq!(work.usage().artifacts, 2);
		assert_eq!(work.usage().encoded_bytes_upper_bound, 2 * expected + 1);
		assert!(work.artifact(expected).is_err());
		fs::write(&path, &exact)?;
		assert_eq!(
			serde_json::to_value(archive.artifact_at_most("legacy", key, expected)?.0)?,
			serde_json::to_value(&descriptor)?
		);
		assert!(archive.artifact_at_most("legacy", key, 0).is_err());
		assert!(
			archive
				.artifact_at_most("legacy", key, MAX_ARTIFACT_BYTES + 1)
				.is_err()
		);
		Ok(())
	}
	#[test]
	fn work_allowances_charge_attempts_and_refuse_without_reset() -> Result<()> {
		for limits in [
			(0, 1, 1),
			(65, 1, 1),
			(1, 0, 1),
			(1, 257, 1),
			(1, 1, 0),
			(1, 1, 64 * 1024 * 1024 + 1),
		] {
			assert!(ProcessedReadBudget::new(limits.0, limits.1, limits.2).is_err());
		}
		let mut budget = ProcessedReadBudget::new(2, 2, 12)?;
		budget.page()?;
		budget.artifact(5)?;
		budget.artifact(5)?;
		assert_eq!(
			budget.usage(),
			ProcessedReadUsage {
				pages: 1,
				artifacts: 2,
				encoded_bytes_upper_bound: 12
			}
		);
		assert_eq!(
			budget
				.artifact(1)
				.unwrap_err()
				.downcast_ref::<ProcessedReadLimit>(),
			Some(&ProcessedReadLimit::Artifacts)
		);
		budget.page()?;
		assert_eq!(
			budget
				.page()
				.unwrap_err()
				.downcast_ref::<ProcessedReadLimit>(),
			Some(&ProcessedReadLimit::Pages)
		);
		let mut bytes = ProcessedReadBudget::new(1, 2, 5)?;
		assert_eq!(
			bytes
				.artifact(5)
				.unwrap_err()
				.downcast_ref::<ProcessedReadLimit>(),
			Some(&ProcessedReadLimit::EncodedBytes)
		);
		assert_eq!(bytes.usage(), ProcessedReadUsage::default());
		bytes.artifact(4)?;
		assert_eq!(bytes.usage().encoded_bytes_upper_bound, 5);
		assert!(bytes.artifact(0).is_err() && bytes.artifact(MAX_ARTIFACT_BYTES + 1).is_err());
		Ok(())
	}
}
