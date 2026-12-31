use crate::{
	artifact_kind::ArtifactKind,
	download::{self, Artifact},
	import::Progress,
	import_hold,
	month_pin::load_month_pin,
	spansh_chain,
};
use anyhow::Result;
use edd_eddn::storage::{load, sync_dir};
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
	kind: ArtifactKind,
	reason: &'static str,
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

/// Artifact IDs by what their checkpoints say.
#[derive(Default)]
struct Checkpoints {
	/// Any at all, in any scope: an import has begun.
	begun: HashSet<String>,
	/// Incomplete or unreadable, in any scope.
	incomplete: HashSet<String>,
	complete_in_scope: HashSet<String>,
}

fn checkpoints(
	root: &Path,
	scope: &str,
	superseded: &HashMap<&str, &'static str>,
) -> Result<Checkpoints> {
	let mut found = Checkpoints::default();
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
		found.begun.insert(id.to_owned());
		// An unreadable checkpoint protects its artifact instead of stopping maintenance.
		match load::<Progress>(&entry.path()) {
			Ok(progress) if progress.complete => {
				if checkpoint_scope == scope {
					found.complete_in_scope.insert(id.to_owned());
				}
			}
			Ok(progress)
				if checkpoint_scope == scope
					&& progress.scope_hash == scope
					&& superseded.contains_key(id) => {}
			_ => {
				found.incomplete.insert(id.to_owned());
			}
		}
	}
	Ok(found)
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
			&& partial.kind.is_rolling()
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

/// Completed generations beyond the newest `keep` of each tier.
fn obsolete(state: &spansh_chain::State, keep: usize) -> HashSet<&str> {
	let mut completed: Vec<_> = state
		.generations
		.iter()
		.filter(|generation| generation.complete && generation.kind.is_rolling())
		.collect();
	completed.sort_unstable_by_key(|g| std::cmp::Reverse((g.cutoff, g.artifact.as_str())));
	let mut counts = HashMap::new();
	let mut obsolete = HashSet::new();
	for generation in completed {
		let count = counts.entry(generation.kind).or_insert(0);
		if *count >= keep {
			obsolete.insert(generation.artifact.as_str());
		}
		*count += 1;
	}
	obsolete
}

/// Removes a download that the site no longer offers. `is_unused` says that nothing needs
/// the bytes of a finished one.
fn retire_download(dir: &Path, id: &str, is_unused: bool) -> Result<Option<&'static str>> {
	if is_unused {
		let artifact = dir.join(format!("{id}.artifact"));
		let Some(_verify) = try_lock(|| download::receipt_lock(&artifact))? else {
			eprintln!("Keeping the old download {id} for now, because it is being verified");
			return Ok(None);
		};
		// Without its receipt, it can be downloaded again if the site returns to it.
		remove_file(&dir.join(format!("{id}.complete.json")))?;
		remove_file(&artifact)?;
	}
	let removed_part = remove_file(&dir.join(format!("{id}.part")))?;
	let removed_offset = remove_file(&dir.join(format!("{id}.part.synced")))?;
	Ok(if is_unused {
		Some("superseded download")
	} else {
		(removed_part || removed_offset).then_some("superseded partial download")
	})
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
	let Some(_download) = try_lock(|| crate::work_lock::take(root, "download.lock"))? else {
		eprintln!("Keeping old downloads for now, because another process holds download.lock");
		return Ok(());
	};
	let Some(_import) = try_lock(|| crate::work_lock::take(root, "import.lock"))? else {
		eprintln!("Keeping old downloads for now, because another process holds import.lock");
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
	let Checkpoints {
		begun,
		incomplete,
		complete_in_scope,
	} = checkpoints(root, scope, &superseded)?;
	// Someone may be reading a finished download while its import is held. A hold that
	// cannot be read is one.
	let is_held =
		import_hold::current(root, chrono::Utc::now()).map_or(true, |hold| hold.is_some());

	let obsolete = obsolete(&state, keep);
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
		if !a.kind.is_rolling() || a.id() != id {
			continue;
		}
		let superseded = superseded.get(id).copied();
		let has_artifact = artifact_path
			.symlink_metadata()
			.is_ok_and(|metadata| metadata.is_file());
		let reason = if (superseded.is_some()
			|| (complete_in_scope.contains(id) && obsolete.contains(id)))
			&& dir.join(format!("{id}.complete.json")).is_file()
			&& has_artifact
		{
			// The coverage chain records completed and superseded generations.
			let Some(_verify) = try_lock(|| download::receipt_lock(&artifact_path))? else {
				eprintln!("Keeping the old download {id} for now, because it is being verified");
				continue;
			};
			remove_file(&artifact_path)?
				.then_some(superseded.unwrap_or("completed rolling generation"))
		} else if current
			.iter()
			.any(|latest| latest.kind == a.kind && latest.url == a.url && latest.etag != a.etag)
		{
			// The site no longer has it, and its import never began, for example for lack of space.
			let is_unused = has_artifact
				&& !is_held
				&& pin.as_deref() != Some(id)
				&& !begun.contains(id)
				&& state.generations.iter().all(|g| g.artifact != id);
			retire_download(&dir, id, is_unused)?
		} else {
			None
		};
		if let Some(reason) = reason {
			sync_dir(&dir)?;
			eprintln!(
				"Deleted the {} download {id} from the root: {reason}",
				a.kind
			);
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
	use crate::encoding::Encoding;
	use crate::spansh_chain::MonthMode;
	use edd_eddn::storage::{atomic, lock};

	fn artifact(kind: ArtifactKind, day: i64) -> Artifact {
		Artifact {
			url: format!("https://example.invalid/{kind}"),
			bytes: 4,
			sha256: None,
			etag: format!("\"{day}\""),
			encoding: Encoding::Gzip,
			kind,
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
		let full = artifact(ArtifactKind::Full, 0);
		let old = artifact(ArtifactKind::Day, 1);
		let protected = artifact(ArtifactKind::Day, 2);
		let latest = artifact(ArtifactKind::Day, 3);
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
		let unreadable = artifact(ArtifactKind::Week, 0);
		let old = artifact(ArtifactKind::Week, 1);
		let latest = artifact(ArtifactKind::Week, 2);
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
		import(&artifact(ArtifactKind::Full, 0), true)?;
		// The chain covers this week already, and it is still being imported.
		import(&artifact(ArtifactKind::Day, 5), true)?;
		let (week, month) = (
			artifact(ArtifactKind::Week, 4),
			artifact(ArtifactKind::Month, 4),
		);
		import(&week, false)?;
		import(&month, false)?;
		let mut events = Vec::new();
		prune(root, "scope", 1, std::slice::from_ref(&week), &mut events)?;
		assert!(events.is_empty() && bytes(&week).exists() && bytes(&month).exists());

		atomic(&root.join(crate::month_pin::BOOTSTRAP_PIN), &month)?;
		import(&artifact(ArtifactKind::Week, 6), true)?;
		import(&artifact(ArtifactKind::Month, 6), true)?;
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
	fn a_download_that_never_began_to_import_goes_when_the_site_has_another() -> Result<()> {
		let test = tempfile::tempdir()?;
		let root = test.path();
		crate::init(root)?;
		let dir = root.join("artifacts");
		let bytes = |a: &Artifact| dir.join(format!("{}.artifact", a.id()));
		let receipt = |a: &Artifact| dir.join(format!("{}.complete.json", a.id()));
		let refused = artifact(ArtifactKind::Month, 1);
		let pinned = artifact(ArtifactKind::Month, 2);
		let begun = artifact(ArtifactKind::Month, 3);
		let elsewhere = artifact(ArtifactKind::Month, 4);
		let latest = artifact(ArtifactKind::Month, 5);
		let week = artifact(ArtifactKind::Week, 1);
		for item in [&refused, &pinned, &begun, &elsewhere, &latest, &week] {
			pin(root, item, "artifact")?;
			atomic(&receipt(item), &"digest")?;
		}
		atomic(&root.join(crate::month_pin::BOOTSTRAP_PIN), &pinned)?;
		checkpoint(root, &begun, "scope", false)?;
		checkpoint(root, &elsewhere, "other-scope", true)?;
		let mut events = Vec::new();
		let mut check = |offered: &[Artifact]| -> Result<Vec<(String, &'static str)>> {
			events.clear();
			prune(root, "scope", 1, offered, &mut events)?;
			Ok(events
				.iter()
				.map(|e| (e.artifact.clone(), e.reason))
				.collect())
		};
		// The next check can still import what the site offers.
		assert_eq!(check(&[])?, []);
		assert_eq!(check(std::slice::from_ref(&week))?, []);
		let offered = [latest.clone(), week.clone()];
		let hold = import_hold::Hold {
			reason: "a reader".into(),
			since: chrono::Utc::now(),
			until: chrono::Utc::now() + chrono::TimeDelta::hours(1),
		};
		atomic(&root.join("import-hold.json"), &hold)?;
		assert_eq!(check(&offered)?, []);
		fs::remove_file(root.join("import-hold.json"))?;
		let verifying = download::receipt_lock(&bytes(&refused))?;
		assert_eq!(check(&offered)?, []);
		drop(verifying);
		assert_eq!(check(&offered)?, [(refused.id(), "superseded download")]);
		assert!(!bytes(&refused).exists() && !receipt(&refused).exists());
		for kept in [&pinned, &begun, &elsewhere, &latest, &week] {
			assert!(bytes(kept).exists() && receipt(kept).exists());
		}
		assert_eq!(check(&offered)?, []);
		Ok(())
	}

	#[test]
	fn superseded_partials_remove_offsets_but_protect_matching_etag_and_checkpoint() -> Result<()> {
		let test = tempfile::tempdir()?;
		let root = test.path();
		crate::init(root)?;
		let dir = root.join("artifacts");
		let old = artifact(ArtifactKind::Month, 1);
		let protected = artifact(ArtifactKind::Month, 2);
		let current = artifact(ArtifactKind::Month, 3);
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
