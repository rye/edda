use crate::{
	download::{self, Artifact},
	import::Progress,
	month_pin::load_month_pin,
	spansh_chain,
};
use anyhow::Result;
use edd_eddn::storage::{load, lock, sync_dir};
use serde::Serialize;
use std::{
	collections::{HashMap, HashSet},
	fs::{self, File},
	io::ErrorKind,
	path::Path,
};

#[derive(Serialize)]
pub(crate) struct Retirement {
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

/// Returns `None` when another process holds the lock.
fn try_lock(acquire: impl FnOnce() -> Result<File>) -> Result<Option<File>> {
	match acquire() {
		Ok(file) => Ok(Some(file)),
		Err(error)
			if error.downcast_ref::<std::io::Error>().is_some_and(|error| {
				error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
			}) =>
		{
			Ok(None)
		}
		Err(error) => Err(error),
	}
}

/// Artifact IDs with an incomplete or unreadable checkpoint in any scope, and
/// those with a complete checkpoint in `scope`.
fn checkpoints(
	root: &Path,
	scope: &str,
	superseded: &HashMap<&str, &'static str>,
) -> Result<(HashSet<String>, HashSet<String>)> {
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
		// An unreadable checkpoint protects its artifact instead of stopping maintenance.
		match load::<Progress>(&entry.path()) {
			Ok(progress) if progress.complete => {
				if checkpoint_scope == scope {
					complete_in_scope.insert(id.to_owned());
				}
			}
			Ok(progress)
				if checkpoint_scope == scope
					&& progress.scope_hash == scope
					&& superseded.contains_key(id) => {}
			_ => {
				incomplete.insert(id.to_owned());
			}
		}
	}
	Ok((incomplete, complete_in_scope))
}

fn covered_superseded_bootstraps(state: &spansh_chain::State) -> HashSet<&str> {
	let chain = spansh_chain::Chain::from_generations(&state.generations);
	state
		.generations
		.iter()
		.filter(|g| {
			!g.complete
				&& chain.continuous_since <= Some(g.cutoff)
				&& Some(g.cutoff) <= chain.covered_until
				&& state.superseded_bootstraps.contains(&g.artifact)
		})
		.map(|g| g.artifact.as_str())
		.collect()
}

/// Imports that stopped halfway and that nobody can go on with. The site offers only the
/// latest dump of each tier, and a later one of the same tier is complete. A pinned month
/// goes on whatever the site offers.
fn overtaken<'a>(state: &'a spansh_chain::State, pinned: Option<&str>) -> HashSet<&'a str> {
	let is_overtaken = |partial: &&spansh_chain::Generation| {
		!partial.complete
			&& rolling(&partial.kind)
			&& Some(partial.artifact.as_str()) != pinned
			&& state.generations.iter().any(|g| {
				g.complete
					&& g.kind == partial.kind
					&& g.source_url == partial.source_url
					&& g.cutoff > partial.cutoff
					&& g.covered_end().is_some()
			})
	};
	let generations = state.generations.iter().filter(is_overtaken);
	generations.map(|g| g.artifact.as_str()).collect()
}

/// Retire rolling bytes that are no longer needed. The newest `keep` completed
/// generations of each tier are always kept, and `keep` is at least one.
pub(crate) fn prune(
	root: &Path,
	scope: &str,
	keep: usize,
	current: &[Artifact],
	retired: &mut Vec<Retirement>,
) -> Result<()> {
	let keep = keep.max(1);
	// Another download, import or shard consumer owns this root; retry next cycle.
	let Some(_download) = try_lock(|| lock(root, "download.lock"))? else {
		eprintln!("Retirement deferred: another process holds download.lock");
		return Ok(());
	};
	let Some(_import) = try_lock(|| lock(root, "import.lock"))? else {
		eprintln!("Retirement deferred: another process holds import.lock");
		return Ok(());
	};
	let dir = root.join("artifacts");
	let state = spansh_chain::State::load(root, scope)?;
	let pin = load_month_pin(root)?.map(|(_, artifact)| artifact.id());
	let mut superseded = HashMap::new();
	for id in overtaken(&state, pin.as_deref()) {
		superseded.insert(id, "superseded partial import");
	}
	for id in covered_superseded_bootstraps(&state) {
		superseded.insert(id, "superseded month bootstrap");
	}
	let (incomplete, complete_in_scope) = checkpoints(root, scope, &superseded)?;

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
		let Ok(a) = load::<Artifact>(&entry.path()) else {
			continue;
		};
		if !rolling(&a.kind) || a.id() != id {
			continue;
		}
		let superseded = superseded.get(id).copied();
		let reason = if (superseded.is_some()
			|| (complete_in_scope.contains(id) && obsolete.contains(id)))
			&& dir.join(format!("{id}.complete.json")).is_file()
			&& artifact_path
				.symlink_metadata()
				.is_ok_and(|metadata| metadata.is_file())
		{
			// The coverage chain records completed and superseded generations.
			let Some(_verify) = try_lock(|| download::receipt_lock(&artifact_path))? else {
				eprintln!("Retirement of {id} deferred: verification in progress");
				continue;
			};
			remove_file(&artifact_path)?
				.then_some(superseded.unwrap_or("completed rolling generation"))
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
	use crate::spansh_chain::MonthMode;
	use edd_eddn::storage::atomic;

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
	fn retention_keeps_newest_protects_unreadable_checkpoints_and_defers_on_locks() -> Result<()> {
		let test = tempfile::tempdir()?;
		let root = test.path();
		crate::init(root)?;
		let dir = root.join("artifacts");
		let unreadable = artifact("week", 0);
		let old = artifact("week", 1);
		let latest = artifact("week", 2);
		for item in [&unreadable, &old, &latest] {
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
		fs::write(
			root.join("imports")
				.join(format!("{}-scope.json", unreadable.id())),
			b"{",
		)?;
		let bytes = |a: &Artifact| dir.join(format!("{}.artifact", a.id()));
		let mut events = Vec::new();
		for held in ["download.lock", "import.lock"] {
			let _held = lock(root, held)?;
			prune(root, "scope", 0, &[], &mut events)?;
			assert!(events.is_empty());
		}
		let verifying = download::receipt_lock(&bytes(&old))?;
		prune(root, "scope", 0, &[], &mut events)?;
		assert!(events.is_empty());
		drop(verifying);
		// A retention of zero still keeps the newest completed generation.
		prune(root, "scope", 0, &[], &mut events)?;
		assert_eq!(events.len(), 1);
		assert_eq!(events[0].artifact, old.id());
		assert!(!bytes(&old).exists());
		assert!(bytes(&latest).exists() && bytes(&unreadable).exists());
		Ok(())
	}

	#[test]
	fn a_partial_import_keeps_its_bytes_until_a_later_dump_of_its_tier_is_complete() -> Result<()> {
		let test = tempfile::tempdir()?;
		let root = test.path();
		crate::init(root)?;
		let dir = root.join("artifacts");
		let import = |item: &Artifact, complete: bool| -> Result<()> {
			pin(root, item, "artifact")?;
			atomic(&dir.join(format!("{}.complete.json", item.id())), &"digest")?;
			checkpoint(root, item, "scope", complete)?;
			let progress = Progress {
				scope_hash: "scope".into(),
				observed_data_cutoff: Some(item.coverage_end),
				complete,
				..Progress::default()
			};
			spansh_chain::record(root, item, &progress, MonthMode::Normal)
		};
		let bytes = |a: &Artifact| dir.join(format!("{}.artifact", a.id()));
		import(&artifact("full", 0), true)?;
		// The chain covers this week already, and it is still being imported.
		import(&artifact("day", 5), true)?;
		let (week, month) = (artifact("week", 4), artifact("month", 4));
		import(&week, false)?;
		import(&month, false)?;
		let mut events = Vec::new();
		prune(root, "scope", 1, std::slice::from_ref(&week), &mut events)?;
		assert!(events.is_empty() && bytes(&week).exists() && bytes(&month).exists());

		atomic(&root.join(crate::month_pin::BOOTSTRAP_PIN), &month)?;
		import(&artifact("week", 6), true)?;
		import(&artifact("month", 6), true)?;
		prune(root, "scope", 1, &[], &mut events)?;
		assert_eq!(events.len(), 1);
		assert_eq!(events[0].reason, "superseded partial import");
		assert!(!bytes(&week).exists() && bytes(&month).exists());
		fs::remove_file(root.join(crate::month_pin::BOOTSTRAP_PIN))?;
		prune(root, "scope", 1, &[], &mut events)?;
		assert!(!bytes(&month).exists());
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
