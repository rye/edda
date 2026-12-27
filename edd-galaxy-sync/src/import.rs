//! Imports one dump or archive, and remembers how far it is.
use crate::{
	archives::archive_needs,
	budget, coverage, database,
	download::{self, Artifact, VerifiedArtifact},
	guard::ResourceGuard,
	interrupt::{check_import_interrupt, finish_work, import_signals},
	projection, reporting, scope,
	spansh_chain::{self, MonthMode},
	typed_import, write_timing,
};
use anyhow::{Result, ensure};
use edd_eddn::storage::atomic;
use edd_galaxy::{
	ArchiveNeeds,
	storage_limit::StorageLimit,
	write_timing::{Phase, observe_blocking, record},
};
use edd_galaxy_store::Writer;
use std::{
	path::{Path, PathBuf},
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

/// One file, and where a sync root keeps its progress.
struct Import<'a> {
	root: &'a Path,
	artifact: &'a Artifact,
	scope_hash: String,
	month_mode: MonthMode,
	progress_path: PathBuf,
}

impl Import<'_> {
	fn is_archive(&self) -> bool {
		self.artifact.kind == "archive"
	}

	fn start(&self) -> Progress {
		Progress {
			scope_hash: self.scope_hash.clone(),
			..Progress::default()
		}
	}

	/// A month that replaces the chain must be allowed to start one.
	fn check_rebootstrap(&self) -> Result<()> {
		if !matches!(self.month_mode, MonthMode::Rebootstrap) {
			return Ok(());
		}
		let state = spansh_chain::State::load(self.root, &self.scope_hash)?;
		let id = self.artifact.id();
		let is_complete = state
			.generations
			.iter()
			.any(|generation| generation.complete && generation.artifact == id);
		if !is_complete {
			spansh_chain::select(
				std::slice::from_ref(self.artifact),
				&state.generations,
				false,
				self.month_mode,
			)?;
		}
		Ok(())
	}

	/// Keeps the progress of a dump in the chain of dumps. Archives have none.
	fn record(&self, progress: &Progress) -> Result<()> {
		if self.is_archive() {
			return Ok(());
		}
		spansh_chain::record(self.root, self.artifact, progress, self.month_mode)
	}

	/// Where to go on after `progress`, or `None` if nothing is left to do.
	async fn resume(
		&self,
		mut progress: Progress,
		writer: &mut Writer,
	) -> Result<Option<Progress>> {
		if self.is_archive() {
			if !progress.complete {
				return Ok(Some(progress));
			}
			// Other files may now have stored what was unknown on an earlier pass.
			let again =
				progress.deferred > 0 && archive_needs(self.artifact)? != ArchiveNeeds::Nothing;
			return Ok(again.then(|| self.start()));
		}
		if progress.complete {
			self.record(&progress)?;
			typed_import::set_merged(writer, self.artifact).await?;
			return Ok(None);
		}
		if typed_import::is_merged(writer, self.artifact).await? {
			eprintln!("{} is already in the galaxy tables", self.artifact.url);
			progress.merged_elsewhere = true;
			progress.complete = true;
			atomic(&self.progress_path, &progress)?;
			self.record(&progress)?;
			return Ok(None);
		}
		Ok(Some(progress))
	}
}

/// Reads the whole file once, to check that it is the one that was published.
async fn verified(
	directory: PathBuf,
	artifact: Artifact,
	stop: Arc<AtomicBool>,
) -> Result<VerifiedArtifact> {
	tokio::task::spawn_blocking(move || {
		download::verified_with_check(&directory, &artifact, false, || {
			check_import_interrupt(&stop)
		})
	})
	.await?
}

// Gap imports rely on the database receipt and replay at most the unreceipted
// daily file. A checkpoint in a sync root is not evidence about another database.
async fn import_verified(
	root: &Path,
	url: Option<&str>,
	a: &Artifact,
	bound: usize,
	guard: &ResourceGuard,
	mode: ImportMode<'_>,
	stop: Arc<AtomicBool>,
) -> Result<ArchiveImport> {
	let (local_checkpoint, month_mode, directory) = match mode {
		ImportMode::Local { month_mode } => (true, month_mode, root),
		ImportMode::Gap { artifact_root } => (false, MonthMode::Normal, artifact_root),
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
	// Held until the coverage is published.
	let _guard = crate::work_lock::take(root, "import.lock")?;
	let scope_hash = scope::Scope::load(root)?.intake();
	let import = Import {
		root,
		artifact: a,
		progress_path: root
			.join("imports")
			.join(format!("{}-{scope_hash}.json", a.id())),
		scope_hash,
		month_mode,
	};
	import.check_rebootstrap()?;
	let data = verified(directory.to_owned(), a.clone(), Arc::clone(&stop)).await?;
	check_import_interrupt(&stop)?;
	let mut writer = projection::writer(database::connect(url).await?).await?;
	let progress = if local_checkpoint {
		Progress::load(&import.progress_path, &import.scope_hash)?
	} else {
		import.start()
	};
	let Some(progress) = import.resume(progress, &mut writer).await? else {
		return Ok(ArchiveImport::default());
	};
	budget::ensure_import(root, a)?;
	let mut budget = budget::Monitor::load(root)?;
	budget.check(writer.connection()).await?;
	import.record(&progress)?;
	let reporting = reporting::Import::open(
		root,
		url,
		guard.reporting.clone(),
		a.id(),
		a.bytes,
		coverage::detail(guard.reporting.coverage_detail)?,
		&progress,
	)
	.await;
	check_import_interrupt(&stop)?;
	let (observer, publisher) = write_timing::start(root, url, "import", guard.fence.clone());
	let handle = tokio::runtime::Handle::current();
	let source = a.clone();
	let guard = guard.clone();
	let checkpoint = local_checkpoint.then(|| import.progress_path.clone());
	let work = move || {
		typed_import::Import {
			artifact: &source,
			data: &data,
			bound,
			stop: &stop,
			guard: &guard,
			limit: &limit,
			checkpoint: checkpoint.as_deref(),
			handle: &handle,
			writer,
			budget,
			reporting,
		}
		.run(progress)
	};
	let finished = async {
		let outcome =
			tokio::task::spawn_blocking(move || observe_blocking(observer, work)).await??;
		if local_checkpoint && !import.is_archive() {
			import.record(&Progress::load(&import.progress_path, &import.scope_hash)?)?;
		}
		Ok(outcome)
	}
	.await;
	// This can take a while, so the import is recorded before.
	publisher.finish().await;
	finished
}

pub(crate) fn timed_checkpoint(write: impl FnOnce() -> Result<()>) -> Result<()> {
	let start = Instant::now();
	let result = write();
	record(Phase::Checkpoint, start, &result, |()| 0);
	result
}
