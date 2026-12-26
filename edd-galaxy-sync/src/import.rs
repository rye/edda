//! Imports one dump or archive, and remembers how far it is.
use crate::{
	archives::archive_needs,
	budget, coverage, database,
	download::{self, Artifact},
	guard::ResourceGuard,
	interrupt::{check_import_interrupt, finish_work, import_signals},
	projection, reporting, scope,
	spansh_chain::{self, MonthMode},
	typed_import, write_timing,
};
use anyhow::{Result, ensure};
use edd_eddn::storage::{atomic, lock};
use edd_galaxy::{
	ArchiveNeeds,
	storage_limit::StorageLimit,
	write_timing::{Phase, observe_blocking, record},
};
use std::{
	path::Path,
	sync::{Arc, atomic::AtomicBool},
	time::Instant,
};

mod progress;

pub(crate) use progress::Progress;

pub(crate) async fn run(
	root: &Path,
	url: Option<&str>,
	a: &Artifact,
	bound: usize,
	guard: &ResourceGuard,
) -> Result<bool> {
	import_with_shutdown(
		root,
		url,
		a,
		bound,
		guard,
		ImportMode::Local {
			month_mode: MonthMode::Normal,
		},
		import_signals()?,
	)
	.await
	.map(|(interrupted, _)| interrupted)
}

pub(crate) async fn import_with_shutdown(
	root: &Path,
	url: Option<&str>,
	a: &Artifact,
	bound: usize,
	guard: &ResourceGuard,
	mode: ImportMode<'_>,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<(bool, ArchiveImport)> {
	let stop = Arc::new(AtomicBool::new(false));
	// Boxed so callers' futures stay small (clippy::large_futures).
	let work = Box::pin(import_verified(
		root,
		url,
		a,
		bound,
		guard,
		mode,
		Arc::clone(&stop),
	));
	finish_work(work, &stop, shutdown, "Import", guard.hosted).await
}

pub(crate) enum ImportMode<'a> {
	Local { month_mode: MonthMode },
	Gap { artifact_root: &'a Path },
}

#[derive(Default)]
pub(crate) struct ArchiveImport {
	pub(crate) duplicates: u64,
	pub(crate) deferred: u64,
}

// Gap imports rely on the database receipt and replay at most the unreceipted
// daily file. A checkpoint in a sync root is not evidence about another database.
#[expect(
	clippy::too_many_lines,
	reason = "the same import lock spans parser checkpoints and coverage publication"
)]
async fn import_verified(
	root: &Path,
	url: Option<&str>,
	a: &Artifact,
	bound: usize,
	guard: &ResourceGuard,
	mode: ImportMode<'_>,
	stop: Arc<AtomicBool>,
) -> Result<ArchiveImport> {
	let local_checkpoint = matches!(mode, ImportMode::Local { .. });
	let month_mode = match mode {
		ImportMode::Local { month_mode } => month_mode,
		ImportMode::Gap { .. } => MonthMode::Normal,
	};
	let limit = StorageLimit::load(root)?;
	guard.check(&limit)?;
	a.validate(true)?;
	ensure!(
		matches!(
			a.kind.as_str(),
			"full" | "day" | "week" | "month" | "archive"
		),
		"unsupported artifact kind"
	);
	let _guard = lock(root, "import.lock")?;
	let scope = scope::Scope::load(root)?;
	let scope_hash = scope.intake();
	if matches!(month_mode, MonthMode::Rebootstrap) {
		let state = spansh_chain::State::load(root, &scope_hash)?;
		if !state
			.generations
			.iter()
			.any(|generation| generation.complete && generation.artifact == a.id())
		{
			spansh_chain::select(
				std::slice::from_ref(a),
				&state.generations,
				false,
				month_mode,
			)?;
		}
	}
	let artifact_root = match mode {
		ImportMode::Local { .. } => root,
		ImportMode::Gap { artifact_root } => artifact_root,
	}
	.to_path_buf();
	let candidate = a.clone();
	let hash_stop = Arc::clone(&stop);
	let artifact = tokio::task::spawn_blocking(move || {
		download::verified_with_check(&artifact_root, &candidate, false, || {
			check_import_interrupt(&hash_stop)
		})
	})
	.await??;
	check_import_interrupt(&stop)?;
	let mut writer = projection::writer(database::connect(url).await?).await?;
	let progress_path = root
		.join("imports")
		.join(format!("{}-{scope_hash}.json", a.id()));
	let mut progress = if local_checkpoint {
		Progress::load(&progress_path, &scope_hash)?
	} else {
		Progress {
			scope_hash: scope_hash.clone(),
			..Progress::default()
		}
	};
	if progress.complete {
		if a.kind == "archive"
			&& archive_needs(a)? != ArchiveNeeds::Nothing
			&& progress.deferred > 0
		{
			// Other files may now have stored what was unknown on an earlier pass.
			progress = Progress {
				scope_hash: scope_hash.clone(),
				..Progress::default()
			};
		} else {
			if a.kind != "archive" {
				spansh_chain::record(root, a, &progress, month_mode)?;
				typed_import::set_merged(&mut writer, a).await?;
			}
			return Ok(ArchiveImport::default());
		}
	}
	if a.kind != "archive" && typed_import::is_merged(&mut writer, a).await? {
		eprintln!("{} is already in the galaxy tables", a.url);
		progress.merged_elsewhere = true;
		progress.complete = true;
		atomic(&progress_path, &progress)?;
		spansh_chain::record(root, a, &progress, month_mode)?;
		return Ok(ArchiveImport::default());
	}
	budget::ensure_import(root, a)?;
	let mut budget = budget::Monitor::load(root)?;
	budget.check(writer.connection()).await?;
	if a.kind != "archive" {
		spansh_chain::record(root, a, &progress, month_mode)?;
	}
	let handle = tokio::runtime::Handle::current();
	let coverage_source = a.clone();
	let guard = guard.clone();
	let detail = coverage::detail(guard.reporting.coverage_detail)?;
	let reporting = reporting::Import::open(
		root,
		url,
		guard.reporting.clone(),
		a.id(),
		a.bytes,
		detail,
		&progress,
	)
	.await;
	check_import_interrupt(&stop)?;
	let (observer, publisher) = write_timing::start(root, url, "import", guard.fence.clone());
	let work = move || -> Result<ArchiveImport> {
		let checkpoint = local_checkpoint.then_some(&*progress_path);
		let outcome = typed_import::Import {
			artifact: &coverage_source,
			data: &artifact,
			bound,
			stop: &stop,
			guard: &guard,
			limit: &limit,
			checkpoint,
			handle: &handle,
			writer,
			budget,
			reporting,
		}
		.run(progress)?;
		if let Some(path) = checkpoint
			&& coverage_source.kind != "archive"
		{
			let progress = Progress::load(path, &scope_hash)?;
			spansh_chain::record(&guard.root, &coverage_source, &progress, month_mode)?;
		}
		Ok(outcome)
	};
	let result = tokio::task::spawn_blocking(move || observe_blocking(observer, work)).await;
	publisher.finish().await;
	result?
}

pub(crate) fn timed_checkpoint(write: impl FnOnce() -> Result<()>) -> Result<()> {
	let start = Instant::now();
	let result = write();
	record(Phase::Checkpoint, start, &result, |()| 0);
	result
}
