use super::{dumps, requests::Reason};
use crate::{
	artifact_kind::ArtifactKind,
	download::{self, Artifact},
	encoding::Encoding,
	guard::ResourceGuard,
	import::{ImportMode, Progress, import_with_shutdown},
	import_hold,
	interrupt::{ImportInterrupted, is_clean_import_stop},
	month_pin::{BOOTSTRAP_PIN, load_month_pin},
	retirement, scope,
	spansh_chain::{self, MonthMode},
};
#[cfg(test)]
use crate::{init, scope::configure_scope};
use anyhow::{Result, ensure};
use edd_eddn::storage::{self, atomic, load};
use serde_json::{Value, json};
use std::{
	fs,
	path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub(crate) struct MaintenancePolicy {
	pub(crate) allow_full: bool,
	pub(crate) retain_completed_per_tier: usize,
	pub(crate) month_mode: MonthMode,
	pub(crate) loopback: bool,
	/// Someone asked for this dump.
	pub(crate) is_requested: bool,
}

impl MaintenancePolicy {
	/// Names the step that failed, for the answer to a request. Interrupts and resource
	/// stops are no failure of a step.
	fn because(self, reason: Reason) -> impl Fn(anyhow::Error) -> anyhow::Error {
		move |error| {
			if self.is_requested && !is_clean_import_stop(&error) {
				error.context(reason)
			} else {
				error
			}
		}
	}
}

pub(super) fn maintenance_error(root: &Path, error: &anyhow::Error) -> Result<Value> {
	let broken = if let Some(broken) = error.downcast_ref::<spansh_chain::BrokenChain>() {
		serde_json::to_value(broken)?
	} else {
		// Keep the last detected break visible across unrelated cycle errors.
		load::<Value>(&root.join("maintenance.json"))
			.map_or(Value::Null, |previous| previous["broken_chain"].clone())
	};
	Ok(
		json!({"at":chrono::Utc::now(),"error":format!("{error:#}"),"broken_chain":broken,
		"coverage":"partial; cycle failed, previous coverage retained"}),
	)
}

pub(crate) enum MaintenanceSnapshot {
	Ready {
		artifact: Artifact,
		policy: MaintenancePolicy,
		reserve: u64,
	},
	Current(Value),
}

pub(crate) async fn maintain_snapshot(
	root: &Path,
	url: Option<&str>,
	bound: usize,
	guard: &ResourceGuard,
	mut shutdown: impl Future<Output = std::io::Result<()>> + Unpin,
	retirements: &mut Vec<retirement::Retirement>,
	prepare: impl AsyncFnOnce(&mut Vec<retirement::Retirement>) -> Result<MaintenanceSnapshot>,
) -> Result<(Value, bool)> {
	let _guard = crate::work_lock::take(root, "reconcile.lock")?;
	let prepared = tokio::select! {
		biased;
		signal = &mut shutdown => {
			signal?;
			return Err(ImportInterrupted.into());
		}
		result = prepare(retirements) => result?,
	};
	let (a, policy, reserve) = match prepared {
		MaintenanceSnapshot::Ready {
			artifact,
			policy,
			reserve,
		} => (artifact, policy, reserve),
		MaintenanceSnapshot::Current(state) => return Ok((state, false)),
	};
	let month_mode = policy.month_mode;
	// Fetch here, not in prepare, so a signal during verification reaches the
	// hash worker instead of waiting for the hash to finish.
	let pinned = |error: anyhow::Error| match month_mode.pin_file() {
		// Interrupts and resource stops say nothing about the artifact.
		Some(file) if !is_clean_import_stop(&error) => error.context(format!(
			"pinned month artifact {} from {file} did not import; the pin stays until it \
			 completes. If its local bytes are missing or corrupt, restore them or clear the \
			 pin as described under periodic Spansh maintenance in docs/GALAXY-SYNC.md",
			a.id()
		)),
		_ => error,
	};
	let resumed = month_mode.pin_file().is_some() && load_month_pin(root)?.is_some();
	let fence = guard.fence.as_ref();
	let known = {
		let intake = scope::Scope::load(root)?.intake();
		dumps::report(root, &spansh_chain::State::load(root, &intake)?)
	};
	super::artifact_status(url, fence, &a, "downloading", None, Some(&known)).await?;
	let fetched = fetch_shown(root, url, guard, &a, policy, reserve, &mut shutdown).await;
	if resumed {
		fetched.map_err(pinned)?;
	} else if let Some(file) = month_mode.pin_file() {
		fetched?;
		// Pin only a verified download. A JSON `null` pin is an operator clear.
		atomic(&root.join(file), &a)?;
		eprintln!(
			"Downloaded the dump of a month, which is used until its import is complete: {}",
			a.id()
		);
	} else {
		fetched.map_err(policy.because(Reason::DownloadFailed))?;
	}
	// The verified dump is on disk, so it can be read while its import waits.
	hold(root, url, fence, &a, &mut shutdown).await?;
	let scope_hash = scope::Scope::load(root)?.intake();
	let checkpoint = root
		.join("imports")
		.join(format!("{}-{scope_hash}.json", a.id()));
	let ordinal = Progress::load(&checkpoint, &scope_hash)?.ordinal;
	super::artifact_status(url, fence, &a, "importing", Some(ordinal), None).await?;
	let (stopped, _) = import_with_shutdown(
		root,
		url,
		&a,
		bound,
		guard,
		ImportMode::Local { month_mode },
		shutdown,
	)
	.await
	.map_err(pinned)?;
	let progress = Progress::load(&checkpoint, &scope_hash)?;
	super::artifact_status(url, fence, &a, "importing", Some(progress.ordinal), None).await?;
	if let Some(file) = month_mode.pin_file() {
		// Successful import has durably published both checkpoint and chain entry.
		fs::remove_file(root.join(file))?;
		storage::sync_dir(root)?;
	}
	retirement::prune(
		root,
		&scope_hash,
		policy.retain_completed_per_tier,
		&[],
		retirements,
	)?;
	let state = spansh_chain::State::load(root, &scope_hash)?;
	Ok((
		json!({"at":chrono::Utc::now(),"artifact":a.id(),"kind":a.kind,
		"merged_elsewhere":progress.merged_elsewhere,
		"data_cutoff":state.generation(&a).and_then(spansh_chain::Generation::covered_end),
		"generation":state.generation(&a).map(spansh_chain::Generation::bounds),
		"rebootstrapped": matches!(month_mode, MonthMode::Rebootstrap),
		"spansh_coverage":state.status()}),
		stopped,
	))
}

/// Downloads a dump, and shows on the way how much has arrived.
async fn fetch_shown(
	root: &Path,
	url: Option<&str>,
	guard: &ResourceGuard,
	a: &Artifact,
	policy: MaintenancePolicy,
	reserve: u64,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<PathBuf> {
	let showing = async {
		match &guard.fence {
			Some(fence) => super::report_received(root, url, fence, a).await,
			None => std::future::pending().await,
		}
	};
	let modes = (policy.loopback, guard.hosted);
	tokio::select! {
		fetched = download::fetch_with_policy(root, a, reserve, modes, shutdown) => fetched,
		never = showing => match never {},
	}
}

async fn hold(
	root: &Path,
	url: Option<&str>,
	fence: Option<&crate::database::Fence>,
	a: &Artifact,
	shutdown: impl Future<Output = std::io::Result<()>> + Unpin,
) -> Result<()> {
	import_hold::wait(root, shutdown, async |hold| {
		let path = root.join("artifacts").join(format!("{}.artifact", a.id()));
		eprintln!(
			"Holding the import of {} until {}: {}",
			path.display(),
			hold.until,
			hold.reason
		);
		super::artifact_status(url, fence, a, "held", None, None).await
	})
	.await
}

fn legacy_month_bootstrap(
	root: &Path,
	scope: &str,
	state: &spansh_chain::State,
	loopback: bool,
) -> Option<Artifact> {
	let artifacts = root.join("artifacts");
	state
		.generations
		.iter()
		.filter(|g| g.kind == ArtifactKind::Month && !g.complete)
		.filter_map(|g| {
			let id = &g.artifact;
			if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
				return None;
			}
			let path = root.join("imports").join(format!("{id}-{scope}.json"));
			let progress = Progress::load(&path, scope).ok()?;
			let manifest: Artifact = load(&artifacts.join(format!("{id}.manifest.json"))).ok()?;
			let source = artifacts
				.join(format!("{id}.artifact"))
				.symlink_metadata()
				.ok()?;
			(progress.ordinal > 0
				&& manifest.kind == ArtifactKind::Month
				&& manifest.id() == *id
				&& manifest.validate(loopback).is_ok()
				&& source.is_file()
				&& source.len() == manifest.bytes
				&& artifacts.join(format!("{id}.complete.json")).is_file())
			.then_some((progress.ordinal, g.cutoff, id, manifest))
		})
		.max_by_key(|&(ordinal, cutoff, id, _)| (ordinal, cutoff, id))
		.map(|(_, _, _, manifest)| manifest)
}

pub(super) async fn prepare_snapshot(
	root: &Path,
	urls: [&str; 4],
	reserve: u64,
	mut policy: MaintenancePolicy,
	retirements: &mut Vec<retirement::Retirement>,
) -> Result<MaintenanceSnapshot> {
	let scope_hash = scope::Scope::load(root)?.intake();
	let state = spansh_chain::State::load(root, &scope_hash)?;
	if let Some((mode, artifact)) = load_month_pin(root)? {
		match mode {
			MonthMode::Rebootstrap => ensure!(
				matches!(policy.month_mode, MonthMode::Rebootstrap),
				"month re-bootstrap is pending; resume with maintain --rebootstrap month --once"
			),
			MonthMode::Bootstrap => ensure!(
				!matches!(policy.month_mode, MonthMode::Rebootstrap),
				"month bootstrap is pending; resume with maintain --bootstrap month"
			),
			MonthMode::Normal => unreachable!("normal maintenance does not pin a month"),
		}
		policy.month_mode = mode;
		eprintln!(
			"Going on with the dump of a month that is already downloaded: {}",
			artifact.id()
		);
		return Ok(MaintenanceSnapshot::Ready {
			artifact,
			policy,
			reserve,
		});
	}
	let needs_bootstrap = matches!(policy.month_mode, MonthMode::Bootstrap)
		&& spansh_chain::Chain::from_generations(&state.generations)
			.covered_until
			.is_none();
	if needs_bootstrap
		&& !root.join(BOOTSTRAP_PIN).try_exists()?
		&& let Some(artifact) = legacy_month_bootstrap(root, &scope_hash, &state, policy.loopback)
	{
		atomic(&root.join(BOOTSTRAP_PIN), &artifact)?;
		eprintln!(
			"Going on with the dump of a month whose import had begun: {}",
			artifact.id()
		);
		return Ok(MaintenanceSnapshot::Ready {
			artifact,
			policy,
			reserve,
		});
	}
	let list = discover_snapshots(root, urls, policy, &state.generations, None).await?;
	let selected = spansh_chain::select(
		&list,
		&state.generations,
		policy.allow_full,
		policy.month_mode,
	);
	retirement::prune(
		root,
		&scope_hash,
		policy.retain_completed_per_tier,
		&list,
		retirements,
	)?;
	let Some(a) = selected? else {
		return Ok(MaintenanceSnapshot::Current(
			json!({"at":chrono::Utc::now(),"result":"no newer snapshot","spansh_coverage":state.status()}),
		));
	};
	if matches!(policy.month_mode, MonthMode::Bootstrap)
		&& (!needs_bootstrap || a.kind != ArtifactKind::Month)
	{
		policy.month_mode = MonthMode::Normal;
	}
	Ok(MaintenanceSnapshot::Ready {
		artifact: a.clone(),
		policy,
		reserve,
	})
}

/// The latest dump of one tier, whether or not the chain covers it already. The chain, the
/// pins and other downloads stay as they are.
pub(super) async fn prepare_request(
	root: &Path,
	urls: [&str; 4],
	reserve: u64,
	mut policy: MaintenancePolicy,
	tier: ArtifactKind,
) -> Result<MaintenanceSnapshot> {
	policy.month_mode = MonthMode::Normal;
	policy.allow_full = false;
	policy.is_requested = true;
	let state = spansh_chain::State::load(root, &scope::Scope::load(root)?.intake())?;
	let chain = spansh_chain::Chain::from_generations(&state.generations);
	ensure!(chain.covered_until.is_some(), Reason::NoBaseline);
	ensure!(load_month_pin(root)?.is_none(), Reason::MonthPending);
	let latest = discover_snapshots(root, urls, policy, &state.generations, Some(tier))
		.await
		.map_err(policy.because(Reason::CheckFailed))?
		.pop();
	let is_complete = |dump: &Artifact| state.generation(dump).is_some_and(|dump| dump.complete);
	let Some(artifact) = latest.filter(|dump| !is_complete(dump)) else {
		return Ok(MaintenanceSnapshot::Current(
			json!({"at":chrono::Utc::now(),"result":ALREADY_IMPORTED}),
		));
	};
	ensure!(
		!spansh_chain::leaves_gap(&artifact, &state.generations),
		Reason::Gap
	);
	Ok(MaintenanceSnapshot::Ready {
		artifact,
		policy,
		reserve,
	})
}

/// The result of a request for a dump that was imported before.
pub(super) const ALREADY_IMPORTED: &str = "already imported";

fn sources(
	urls: [&str; 4],
	allow_full: bool,
	requested: Option<ArtifactKind>,
) -> Vec<(String, ArtifactKind)> {
	urls.into_iter()
		.zip(ArtifactKind::DUMPS)
		.filter(|(_, kind)| match requested {
			Some(tier) => *kind != ArtifactKind::Full && *kind == tier,
			None => *kind != ArtifactKind::Full || allow_full,
		})
		.map(|(url, kind)| (url.to_owned(), kind))
		.collect()
}

#[cfg(test)]
#[test]
fn manual_requests_probe_only_the_configured_tier() {
	let urls = ["full.gz", "day.gz", "week.gz", "month.gz"];
	for full in [false, true] {
		for tier in [ArtifactKind::Day, ArtifactKind::Week, ArtifactKind::Month] {
			assert_eq!(
				sources(urls, full, Some(tier)),
				[(format!("{tier}.gz"), tier)]
			);
		}
		assert_eq!(sources(urls, full, Some(ArtifactKind::Full)).len(), 0);
		assert_eq!(sources(urls, full, None).len(), 3 + usize::from(full));
	}
}

async fn discover_snapshots(
	root: &Path,
	urls: [&str; 4],
	policy: MaintenancePolicy,
	generations: &[spansh_chain::Generation],
	requested: Option<ArtifactKind>,
) -> Result<Vec<Artifact>> {
	let mut list = Vec::new();
	for (url, kind) in sources(urls, policy.allow_full, requested) {
		let imported = generations
			.iter()
			.filter(|generation| {
				generation.complete
					&& generation.kind == kind
					&& generation.source_url == url
					&& !generation.etag.is_empty()
			})
			.max_by_key(|generation| generation.cutoff);
		let previous = imported.and_then(|generation| {
			["discovered", "manifest"].into_iter().find_map(|suffix| {
				let path = root
					.join("artifacts")
					.join(format!("{}.{suffix}.json", generation.artifact));
				load::<Artifact>(&path)
					.ok()
					.filter(|artifact| artifact.id() == generation.artifact)
			})
		});
		let Some(a) = download::discover_changed(
			Artifact {
				url,
				kind,
				encoding: Encoding::Gzip,
				bytes: 1,
				etag: r#""probe""#.into(),
				sha256: None,
				coverage_start: chrono::DateTime::UNIX_EPOCH,
				coverage_end: chrono::Utc::now(),
			},
			policy.loopback,
			imported.map(|generation| generation.etag.as_str()),
			previous.as_ref().map(|artifact| artifact.coverage_end),
		)
		.await?
		else {
			if let Some(previous) = previous {
				remember(root, &previous);
				list.push(previous);
			}
			continue;
		};
		atomic(
			&root
				.join("artifacts")
				.join(format!("{}.discovered.json", a.id())),
			&a,
		)?;
		remember(root, &a);
		list.push(a);
	}
	Ok(list)
}

/// Only the dashboard needs it, so a failure does not end the pass.
fn remember(root: &Path, artifact: &Artifact) {
	if artifact.kind != ArtifactKind::Full
		&& let Err(error) = dumps::remember(root, artifact)
	{
		eprintln!(
			"warning: the dashboard may show an old Spansh {} dump as the latest, because the new one could not be noted: {error:#}",
			artifact.kind
		);
	}
}

#[cfg(test)]
#[tokio::test]
async fn legacy_bootstrap_pins_furthest_checkpoint_and_retires_superseded_dump() -> Result<()> {
	let fixture = tempfile::tempdir()?;
	let root = fixture.path();
	init(root)?;
	let scope = configure_scope(root)?.intake();
	let input = root.join("source.gz");
	fs::write(&input, b"fixture")?;
	let older = Artifact {
		url: "https://example.invalid/month".into(),
		kind: ArtifactKind::Month,
		encoding: Encoding::Gzip,
		bytes: 7,
		etag: r#""old""#.into(),
		sha256: None,
		coverage_start: chrono::DateTime::UNIX_EPOCH,
		coverage_end: "2026-12-10T04:00:00Z".parse()?,
	};
	let newer = Artifact {
		etag: r#""new""#.into(),
		coverage_end: "2026-12-11T04:00:00Z".parse()?,
		..older.clone()
	};
	let mut paths = Vec::new();
	for (artifact, ordinal) in [(&older, 150), (&newer, 5)] {
		let source = download::adopt(root, artifact, &input)?;
		let checkpoint = root
			.join("imports")
			.join(format!("{}-{scope}.json", artifact.id()));
		let progress = Progress {
			scope_hash: scope.clone(),
			ordinal,
			..Progress::default()
		};
		atomic(&checkpoint, &progress)?;
		spansh_chain::record(root, artifact, &progress, MonthMode::Normal)?;
		paths.push((source, checkpoint));
	}

	let mut retired = Vec::new();
	let prepared = prepare_snapshot(
		root,
		["unused"; 4],
		0,
		MaintenancePolicy {
			allow_full: false,
			month_mode: MonthMode::Bootstrap,
			loopback: false,
			retain_completed_per_tier: 1,
			is_requested: false,
		},
		&mut retired,
	)
	.await?;

	let MaintenanceSnapshot::Ready {
		artifact, policy, ..
	} = prepared
	else {
		anyhow::bail!("legacy bootstrap did not select an artifact");
	};
	assert_eq!(artifact.id(), older.id());
	assert_eq!(
		load::<Artifact>(&root.join(BOOTSTRAP_PIN))?.id(),
		older.id()
	);
	assert!(retired.is_empty());
	assert!(paths[1].0.is_file());

	let mut progress = Progress::load(&paths[0].1, &scope)?;
	assert_eq!(progress.ordinal, 150);
	progress.complete = true;
	spansh_chain::record(root, &artifact, &progress, policy.month_mode)?;
	atomic(&paths[0].1, &progress)?;
	fs::remove_file(root.join(BOOTSTRAP_PIN))?;
	retirement::prune(root, &scope, 1, &[], &mut retired)?;
	assert!(retired.is_empty());
	assert!(paths[1].0.is_file());

	let day = Artifact {
		kind: ArtifactKind::Day,
		..newer.clone()
	};
	spansh_chain::record(root, &day, &progress, MonthMode::Normal)?;
	retirement::prune(root, &scope, 1, &[], &mut retired)?;
	assert_eq!(retired.len(), 1);
	assert!(paths[0].0.is_file());
	assert!(!paths[1].0.exists());
	assert!(paths[1].0.with_extension("complete.json").is_file());
	assert_eq!(Progress::load(&paths[1].1, &scope)?.ordinal, 5);
	Ok(())
}
