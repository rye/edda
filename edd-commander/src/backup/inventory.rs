//! The files in the archive directory, without their content.
use super::{AuditMode, budget, private_entry};
use crate::RebindLimits;
use crate::archive::valid_key;
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, time::Instant};

/// Checks that the archive holds only expected files within the limits, and
/// `artifacts` record files.
pub(super) fn check_files(
	root: &Path,
	artifacts: u64,
	limits: &RebindLimits,
	started: Instant,
	mode: AuditMode<'_>,
) -> Result<()> {
	let RebindLimits {
		max_files,
		max_archive_bytes,
		max_seconds,
		..
	} = *limits;
	let mut files = 0u64;
	let mut file_bytes = 0u64;
	let mut fs_artifacts = 0u64;
	for entry in fs::read_dir(root)? {
		budget(started, max_seconds)?;
		let entry = entry?;
		let name = entry
			.file_name()
			.into_string()
			.map_err(|_not_utf8| anyhow::anyhow!("invalid commander archive entry name"))?;
		// Companion latest-file state is a separate authority. Its private
		// namespace is preserved but not interpreted/counted as journal facts.
		// The runtime bundle verifies its own bounded snapshot separately.
		if name == "records" || name == "batches" || name == "companion" {
			let parent = private_entry(&entry.path(), true, 0)?;
			#[cfg(unix)]
			{
				use std::os::unix::fs::MetadataExt;
				ensure!(
					parent.dev() == fs::symlink_metadata(root)?.dev(),
					"commander raw parents span unmeasured filesystems"
				);
			}
			#[cfg(not(unix))]
			{
				let _ = parent;
			}
			continue;
		}
		ensure!(
			[
				"store.lock",
				"enrollment.json",
				"processing.jsonl",
				".commander-authority"
			]
			.contains(&name.as_str())
				|| (name == ".restore-incomplete" && mode.restore_marker().is_some())
				|| (name == ".commander-rebind-intent" && mode.rebind_intent().is_some())
				|| (name == ".commander-upgrade-intent" && mode.upgrade_intent().is_some()),
			"unexpected commander archive file or unfinished receipt scratch"
		);
		let m = private_entry(&entry.path(), false, max_archive_bytes)?;
		files += 1;
		file_bytes = file_bytes
			.checked_add(m.len())
			.context("commander archive size overflow")?;
	}
	for (folder, kind) in [("records", "legacy"), ("batches", "batch")] {
		let parent = root.join(folder);
		private_entry(&parent, true, 0)?;
		for entry in fs::read_dir(parent)? {
			budget(started, max_seconds)?;
			let entry = entry?;
			let name = entry
				.file_name()
				.into_string()
				.map_err(|_not_utf8| anyhow::anyhow!("invalid commander artifact name"))?;
			ensure!(
				valid_key(kind, &name),
				"unexpected commander artifact or unfinished scratch"
			);
			let m = private_entry(&entry.path(), false, 8_388_608)?;
			files += 1;
			fs_artifacts += 1;
			file_bytes = file_bytes
				.checked_add(m.len())
				.context("commander archive size overflow")?;
			ensure!(
				files <= u64::from(max_files) && file_bytes <= max_archive_bytes,
				"commander filesystem inventory exceeds backup limits"
			);
		}
	}
	ensure!(
		files <= u64::from(max_files)
			&& file_bytes <= max_archive_bytes
			&& fs_artifacts == artifacts,
		"commander artifact/filesystem inventory differs"
	);
	Ok(())
}
