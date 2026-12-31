//! Stops long work after a signal without losing what is done.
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
			eprintln!("{operation} shutdown requested; finishing the current step first");
			let result = if hosted {
				work.await
			} else if let Ok(result) = tokio::time::timeout(SHUTDOWN_DEADLINE, work).await {
				result
			} else {
				eprintln!("error: {operation} did not finish the current step within 30 seconds, so it ends now. Run the command again to go on from the last checkpoint");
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
		f.write_str("interrupted before the work was complete; run the command again to go on")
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
/// there is no room for more. Context added to a [`ResourceStop`] names what it cost,
/// such as the archive of a gap, and makes it a failure to record.
pub(crate) fn is_clean_import_stop(err: &anyhow::Error) -> bool {
	let stop = err.downcast_ref::<ResourceStop>();
	import_interrupted(err) || stop.is_some_and(|stop| stop.to_string() == err.to_string())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_resource_stop_is_clean_until_context_names_what_it_cost() {
		let stop = || anyhow::Error::from(ResourceStop::new("disk"));
		assert_eq!(stop().to_string(), "RESOURCE STOP: disk");
		assert!(is_clean_import_stop(&stop()));
		let caused = anyhow::anyhow!("no such volume").context(ResourceStop::new("disk"));
		assert!(is_clean_import_stop(&caused));
		assert!(!is_clean_import_stop(
			&stop().context("live messages are not merged")
		));
		let interrupted = anyhow::Error::from(ImportInterrupted);
		assert!(is_clean_import_stop(&interrupted));
		assert!(is_clean_import_stop(&interrupted.context("a step")));
		let text = anyhow::anyhow!("RESOURCE STOP: only the same words");
		assert!(!is_clean_import_stop(&text));
	}
}
