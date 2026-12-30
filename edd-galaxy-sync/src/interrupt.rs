//! Stops long work after a signal without losing what is done.
use crate::gaps::ArchiveFailure;
use anyhow::Result;
use edd_galaxy::storage_limit::ResourceStop;
use std::{
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::Duration,
};

#[cfg(unix)]
pub(crate) fn import_signals() -> std::io::Result<impl Future<Output = std::io::Result<()>>> {
	use tokio::signal::unix::{SignalKind, signal};
	let mut interrupt = signal(SignalKind::interrupt())?;
	let mut terminate = signal(SignalKind::terminate())?;
	Ok(async move {
		tokio::select! {
			_ = interrupt.recv() => {}
			_ = terminate.recv() => {}
		}
		Ok(())
	})
}

#[cfg(not(unix))]
pub(crate) fn import_signals() -> std::io::Result<impl Future<Output = std::io::Result<()>>> {
	Ok(tokio::signal::ctrl_c())
}

pub(crate) async fn finish_import<T>(
	work: impl Future<Output = Result<T>>,
	stop: &AtomicBool,
	shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<(bool, T)> {
	finish_work(work, stop, shutdown, "Import", false).await
}

pub(crate) async fn interruptible_blocking<T: Send + 'static>(
	shutdown: impl Future<Output = std::io::Result<()>>,
	task: impl FnOnce(&AtomicBool) -> Result<T> + Send + 'static,
) -> Result<T> {
	interruptible_artifact(shutdown, task, false).await
}

pub(crate) async fn interruptible_artifact<T: Send + 'static>(
	shutdown: impl Future<Output = std::io::Result<()>>,
	task: impl FnOnce(&AtomicBool) -> Result<T> + Send + 'static,
	hosted: bool,
) -> Result<T> {
	let stop = Arc::new(AtomicBool::new(false));
	let worker_stop = Arc::clone(&stop);
	let work = async { tokio::task::spawn_blocking(move || task(&worker_stop)).await? };
	let (stopped, value) = finish_work(work, &stop, shutdown, "Artifact operation", hosted).await?;
	if stopped {
		return Err(ImportInterrupted.into());
	}
	Ok(value)
}

pub(crate) async fn finish_work<T>(
	work: impl Future<Output = Result<T>>,
	stop: &AtomicBool,
	shutdown: impl Future<Output = std::io::Result<()>>,
	operation: &str,
	hosted: bool,
) -> Result<(bool, T)> {
	const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(30);
	tokio::pin!(work);
	tokio::select! {
		biased;
		signal = shutdown => {
			stop.store(true, Ordering::Relaxed);
			eprintln!("{operation} shutdown requested; waiting for active work");
			let result = if hosted {
				work.await
			} else if let Ok(result) = tokio::time::timeout(SHUTDOWN_DEADLINE, work).await {
				result
			} else {
				eprintln!("{operation} shutdown timed out after 30 seconds; resume from the last published checkpoint");
				// Dropping the runtime would wait for the blocking worker.
				std::process::exit(124);
			};
			signal?;
			result.map(|outcome| (true, outcome))
		}
		result = &mut work => result.map(|outcome| (false, outcome)),
	}
}

#[derive(Debug)]
pub(crate) struct ImportInterrupted;

impl std::fmt::Display for ImportInterrupted {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("import interrupted; durable checkpoint retained")
	}
}

impl std::error::Error for ImportInterrupted {}

pub(crate) fn check_import_interrupt(stop: &AtomicBool) -> Result<()> {
	if stop.load(Ordering::Relaxed) {
		return Err(ImportInterrupted.into());
	}
	Ok(())
}

pub(crate) fn import_interrupted(err: &anyhow::Error) -> bool {
	err.is::<ImportInterrupted>()
		|| err
			.chain()
			.filter_map(|cause| cause.downcast_ref::<std::io::Error>())
			.filter_map(std::io::Error::get_ref)
			.any(<dyn std::error::Error + Send + Sync>::is::<ImportInterrupted>)
}

/// Whether an import ended early without a failure to record: it was interrupted, or
/// there is no room for more. An archive of a gap that ran out of room does count as a
/// failure, which names its day.
pub(crate) fn is_clean_import_stop(err: &anyhow::Error) -> bool {
	import_interrupted(err) || (err.is::<ResourceStop>() && !err.is::<ArchiveFailure>())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_resource_stop_is_clean_below_context_unless_it_cost_an_archive() {
		let stop = || anyhow::Error::from(ResourceStop::new("disk"));
		assert_eq!(stop().to_string(), "RESOURCE STOP: disk");
		assert!(is_clean_import_stop(&stop()));
		assert!(is_clean_import_stop(&stop().context("a step")));
		assert!(is_clean_import_stop(&ImportInterrupted.into()));
		let archive = || ArchiveFailure {
			action: "import",
			day: chrono::NaiveDate::default(),
			family: "Commodity",
		};
		assert!(!is_clean_import_stop(&stop().context(archive())));
		let interrupted = anyhow::Error::from(ImportInterrupted).context(archive());
		assert!(is_clean_import_stop(&interrupted));
		let text = anyhow::anyhow!("RESOURCE STOP: only the same words");
		assert!(!is_clean_import_stop(&text));
	}
}
