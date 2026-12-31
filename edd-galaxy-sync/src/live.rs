//! The live side of `maintain` for the typed tables: it merges the messages of
//! the spool, acknowledges them, and thins old history.
use crate::{
	checkpoint, database,
	guard::ResourceGuard,
	patience::Patience,
	worker::{self, is_final},
	write_timing,
};
use anyhow::Result;
use edd_eddn::{retention, retry::DEFAULT_PATIENCE_SECONDS};
use edd_galaxy::write_timing::observe;
use edd_galaxy_store::{DAYS_KEPT, thin_history};
use std::{path::Path, time::Duration};
use tokio::{runtime::Handle, sync::watch, task::JoinHandle};

/// How long to wait before starting again after an error.
const RECOVERY: Duration = Duration::from_secs(30);
const THIN: Duration = Duration::from_hours(1);

/// A thread of its own, since spool reads and writes block.
pub(crate) struct Intake {
	stop: watch::Sender<bool>,
	task: JoinHandle<Result<()>>,
	finished: bool,
}

impl Intake {
	/// Merges until it is stopped, or with `once` until no message waits.
	pub(crate) fn start(root: &Path, url: Option<&str>, guard: &ResourceGuard, once: bool) -> Self {
		let (stop, stopping) = watch::channel(false);
		let (root, guard, handle) = (root.to_owned(), guard.clone(), Handle::current());
		let url = url.map(str::to_owned);
		let task = tokio::task::spawn_blocking(move || {
			handle.block_on(run(&root, url.as_deref(), &guard, once, stopping))
		});
		Self {
			stop,
			task,
			finished: false,
		}
	}

	/// Completes when merging ends, which without `once` means that only a new
	/// process can go on.
	pub(crate) async fn ended(&mut self) -> Result<()> {
		let result = (&mut self.task).await;
		self.finished = true;
		result?
	}

	/// Sending `true` has the effect of [`Self::stop`], without the wait.
	pub(crate) fn stopper(&self) -> watch::Sender<bool> {
		self.stop.clone()
	}

	/// Lets the merge that runs finish and acknowledges it.
	pub(crate) async fn stop(mut self) -> Result<()> {
		self.stop.send_replace(true);
		if self.finished {
			return Ok(());
		}
		self.ended().await
	}
}

impl Drop for Intake {
	fn drop(&mut self) {
		self.stop.send_replace(true);
	}
}

async fn stopped(mut stopping: watch::Receiver<bool>) -> std::io::Result<()> {
	// A sender that is gone means the same.
	let _ = stopping.wait_for(|stopping| *stopping).await;
	Ok(())
}

async fn run(
	root: &Path,
	url: Option<&str>,
	guard: &ResourceGuard,
	once: bool,
	stopping: watch::Receiver<bool>,
) -> Result<()> {
	let history = async {
		while let Err(error) = thin(url, once).await {
			eprintln!(
				"warning: the old history of prices and influence could not be thinned out: {error:#}"
			);
			if once {
				break;
			}
			tokio::time::sleep(RECOVERY).await;
		}
		if !once {
			std::future::pending::<()>().await;
		}
	};
	let merging = messages(root, url, guard, once, &stopping);
	if once {
		return tokio::join!(merging, history).0;
	}
	tokio::select! {
		result = merging => result,
		() = history => Ok(()),
	}
}

async fn messages(
	root: &Path,
	url: Option<&str>,
	guard: &ResourceGuard,
	once: bool,
	stopping: &watch::Receiver<bool>,
) -> Result<()> {
	let (observer, publisher) = write_timing::start(root, url, "eddn", None);
	let merging = async {
		loop {
			let retention = (!once).then_some(retention::Policy {
				age_seconds: retention::DEFAULT_AGE_SECONDS,
				// Capture reports its own, and the smaller one applies.
				quota_bytes: edd_eddn::DEFAULT_QUEUE_BYTES,
			});
			let options = worker::Options {
				once,
				replay_from: None,
				checkpoints: checkpoint::Policy::default(),
				retention,
				patience: Patience::new(
					Duration::from_secs(DEFAULT_PATIENCE_SECONDS),
					stopped(stopping.clone()),
				),
			};
			let run = Box::pin(worker::run(root, url, options, guard));
			let Err(error) = run.await else {
				return Ok(());
			};
			if once || *stopping.borrow() || is_final(&error) {
				return Err(error.context("live messages are not merged"));
			}
			eprintln!(
				"warning: live messages are not merged; trying again in {} seconds: {error:#}",
				RECOVERY.as_secs()
			);
			tokio::select! {
				_ = stopped(stopping.clone()) => return Ok(()),
				() = tokio::time::sleep(RECOVERY) => {}
			}
		}
	};
	let result = observe(observer, merging).await;
	publisher.finish().await;
	result
}

/// Thins the history of days that are long over, soon after another one is.
async fn thin(url: Option<&str>, once: bool) -> Result<()> {
	let mut db = database::connect_asynchronous(url).await?;
	loop {
		let deleted = thin_history(&mut db, DAYS_KEPT).await?;
		if deleted > 0 {
			eprintln!(
				"Thinned out the old history of prices and influence: deleted {deleted} rows"
			);
		}
		if once {
			return Ok(());
		}
		tokio::time::sleep(THIN).await;
	}
}
