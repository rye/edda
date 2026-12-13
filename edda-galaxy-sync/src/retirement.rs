use crate::{
	Artifact, Progress, download, spansh_chain,
	storage::{load, lock, sync_dir},
};
use anyhow::Result;
use serde::Serialize;
use std::{
	collections::{HashMap, HashSet},
	fs,
	io::ErrorKind,
	path::Path,
};

#[derive(Serialize)]
pub struct Retirement {
	artifact: String,
	kind: String,
	reason: &'static str,
}

fn rolling(kind: &str) -> bool {
	matches!(kind, "day" | "week" | "month")
}

fn remove_file(path: &Path) -> Result<bool> {
	match fs::remove_file(path) {
		Ok(()) => Ok(true),
		Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
		Err(error) => Err(error.into()),
	}
}

pub fn prune(
	root: &Path,
	scope: &str,
	keep: usize,
	current: &[Artifact],
	retired: &mut Vec<Retirement>,
) -> Result<()> {
	let _download = lock(root, "download.lock")?;
	let _import = lock(root, "import.lock")?;
	let dir = root.join("artifacts");
	let state = spansh_chain::State::load(root, scope)?;
	let mut incomplete = HashSet::new();
	let mut complete_in_scope = HashSet::new();
	for entry in fs::read_dir(root.join("imports"))? {
		let entry = entry?;
		let name = entry.file_name();
		let Some((id, checkpoint_scope)) = name
			.to_str()
			.and_then(|name| name.strip_suffix(".json"))
			.and_then(|name| name.split_once('-'))
		else {
			continue;
		};
		if id.len() != 64 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
			continue;
		}
		if !Progress::load(&entry.path(), checkpoint_scope)?.complete {
			incomplete.insert(id.to_owned());
		} else if checkpoint_scope == scope {
			complete_in_scope.insert(id.to_owned());
		}
	}

	let mut completed: Vec<_> = state
		.generations
		.iter()
		.filter(|generation| generation.complete && rolling(&generation.kind))
		.collect();
	completed.sort_unstable_by_key(|g| std::cmp::Reverse((g.cutoff, g.artifact.as_str())));
	let mut counts = HashMap::new();
	let mut obsolete = HashSet::new();
	for generation in completed {
		let count = counts.entry(&generation.kind).or_insert(0);
		if *count >= keep {
			obsolete.insert(generation.artifact.as_str());
		}
		*count += 1;
	}

	for entry in fs::read_dir(&dir)? {
		let entry = entry?;
		let name = entry.file_name();
		let Some(id) = name
			.to_str()
			.and_then(|name| name.strip_suffix(".manifest.json"))
		else {
			continue;
		};
		let artifact_path = dir.join(format!("{id}.artifact"));
		let part = dir.join(format!("{id}.part"));
		let offset = dir.join(format!("{id}.part.synced"));
		if incomplete.contains(id)
			|| !(artifact_path.try_exists()? || part.try_exists()? || offset.try_exists()?)
		{
			continue;
		}
		let a: Artifact = load(&entry.path())?;
		if !rolling(&a.kind) || a.id() != id {
			continue;
		}
		let reason = if complete_in_scope.contains(id)
			&& obsolete.contains(id)
			&& dir.join(format!("{id}.complete.json")).is_file()
			&& artifact_path
				.symlink_metadata()
				.is_ok_and(|metadata| metadata.is_file())
		{
			// Complete chain entry and checkpoint are the durable deletion markers.
			let _verify = download::receipt_lock(&artifact_path)?;
			remove_file(&artifact_path)?.then_some("completed rolling generation")
		} else if current
			.iter()
			.any(|latest| latest.kind == a.kind && latest.url == a.url && latest.etag != a.etag)
		{
			let removed_part = remove_file(&part)?;
			let removed_offset = remove_file(&offset)?;
			(removed_part || removed_offset).then_some("superseded partial download")
		} else {
			None
		};
		if let Some(reason) = reason {
			sync_dir(&dir)?;
			eprintln!("Retired {} {id}: {reason}", a.kind);
			retired.push(Retirement {
				artifact: id.into(),
				kind: a.kind,
				reason,
			});
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{spansh_chain::MonthMode, storage::atomic};

	fn artifact(kind: &str, day: i64) -> Artifact {
		Artifact {
			url: format!("https://example.invalid/{kind}"),
			bytes: 4,
			sha256: None,
			etag: format!("\"{day}\""),
			encoding: "gzip".into(),
			kind: kind.into(),
			coverage_start: chrono::DateTime::UNIX_EPOCH,
			coverage_end: "2026-12-01T04:00:00Z"
				.parse::<chrono::DateTime<chrono::Utc>>()
				.unwrap()
				+ chrono::TimeDelta::days(day),
		}
	}

	fn pin(root: &Path, artifact: &Artifact, suffix: &str) -> Result<()> {
		let dir = root.join("artifacts");
		let id = artifact.id();
		atomic(&dir.join(format!("{id}.manifest.json")), artifact)?;
		fs::write(dir.join(format!("{id}.{suffix}")), b"dump")?;
		Ok(())
	}

	fn checkpoint(root: &Path, artifact: &Artifact, scope: &str, complete: bool) -> Result<()> {
		atomic(
			&root
				.join("imports")
				.join(format!("{}-{scope}.json", artifact.id())),
			&Progress {
				scope_hash: scope.into(),
				complete,
				..Progress::default()
			},
		)
	}

	#[test]
	fn completed_marker_allows_retirement_after_restart_and_preserves_resume_and_full() -> Result<()>
	{
		let test = tempfile::tempdir()?;
		let root = test.path();
		crate::init(root)?;
		let dir = root.join("artifacts");
		let full = artifact("full", 0);
		let old = artifact("day", 1);
		let protected = artifact("day", 2);
		let latest = artifact("day", 3);
		for item in [&full, &old, &protected, &latest] {
			pin(root, item, "artifact")?;
			atomic(&dir.join(format!("{}.complete.json", item.id())), &"digest")?;
			checkpoint(root, item, "scope", true)?;
			spansh_chain::record(
				root,
				item,
				&Progress {
					scope_hash: "scope".into(),
					complete: true,
					..Progress::default()
				},
				MonthMode::Normal,
			)?;
		}
		checkpoint(root, &protected, "other-scope", false)?;
		let bytes = |a: &Artifact| dir.join(format!("{}.artifact", a.id()));
		// The durable coverage and checkpoint writes survived, but the unlink never ran.
		assert!(bytes(&old).exists());
		let mut events = Vec::new();
		prune(root, "scope", 1, &[], &mut events)?;
		assert_eq!(events.len(), 1);
		assert_eq!(events[0].artifact, old.id());
		assert!(!bytes(&old).exists());
		assert!(dir.join(format!("{}.complete.json", old.id())).exists());
		assert!(dir.join(format!("{}.manifest.json", old.id())).exists());
		assert!(bytes(&full).exists() && bytes(&protected).exists() && bytes(&latest).exists());
		prune(root, "scope", 1, &[], &mut events)?;
		assert_eq!(events.len(), 1);
		assert_eq!(
			spansh_chain::State::load(root, "scope")?.generations.len(),
			4
		);
		Ok(())
	}

	#[test]
	fn superseded_partials_remove_offsets_but_protect_matching_etag_and_checkpoint() -> Result<()> {
		let test = tempfile::tempdir()?;
		let root = test.path();
		crate::init(root)?;
		let dir = root.join("artifacts");
		let old = artifact("month", 1);
		let protected = artifact("month", 2);
		let current = artifact("month", 3);
		for item in [&old, &protected, &current] {
			pin(root, item, "part")?;
			atomic(&dir.join(format!("{}.part.synced", item.id())), &4)?;
		}
		checkpoint(root, &protected, "scope", false)?;
		let mut events = Vec::new();
		prune(
			root,
			"scope",
			1,
			std::slice::from_ref(&current),
			&mut events,
		)?;
		assert_eq!(events.len(), 1);
		assert_eq!(events[0].artifact, old.id());
		for suffix in ["part", "part.synced"] {
			assert!(!dir.join(format!("{}.{suffix}", old.id())).exists());
			assert!(dir.join(format!("{}.{suffix}", protected.id())).exists());
			assert!(dir.join(format!("{}.{suffix}", current.id())).exists());
		}
		Ok(())
	}
}
