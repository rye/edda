//! A time-limited hold that keeps maintenance running but delays its next import.

use crate::interrupt::ImportInterrupted;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use edd_eddn::storage::{self, atomic, load};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{fs, path::Path, time::Duration};

const FILE: &str = "import-hold.json";
/// How soon a waiting import notices that its hold was released or changed.
const RECHECK: Duration = Duration::from_secs(5);

#[derive(clap::Subcommand)]
pub(crate) enum Command {
	/// Delay imports that have not started. A new hold replaces the current one.
	Set {
		/// The hold ends by itself after this many hours.
		#[arg(long, value_parser = clap::value_parser!(u32).range(1..=72))]
		hours: u32,
		/// Why imports wait. Maintenance logs it.
		#[arg(long)]
		reason: String,
	},
	/// End the hold now. A waiting import starts within seconds.
	Release,
	/// Print the current hold, or `null`.
	Show,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Hold {
	pub(crate) reason: String,
	pub(crate) since: DateTime<Utc>,
	pub(crate) until: DateTime<Utc>,
}

/// The hold in force at `now`. An unreadable file is an error, so it cannot let
/// an import start.
pub(crate) fn current(root: &Path, now: DateTime<Utc>) -> Result<Option<Hold>> {
	let path = root.join(FILE);
	if !path.try_exists()? {
		return Ok(None);
	}
	let hold: Hold = match load(&path) {
		Ok(hold) => hold,
		// Released between the two calls.
		Err(_) if !path.try_exists()? => return Ok(None),
		Err(error) => {
			return Err(error).with_context(|| {
				format!(
					"cannot read {}; set the hold again or release it",
					path.display()
				)
			});
		}
	};
	Ok((hold.until > now).then_some(hold))
}

pub(crate) fn run(root: &Path, command: Command) -> Result<()> {
	let now = Utc::now();
	match command {
		Command::Set { hours, reason } => {
			ensure!(!reason.trim().is_empty(), "give a reason for the hold");
			let hold = Hold {
				reason,
				since: now,
				until: now + chrono::TimeDelta::hours(hours.into()),
			};
			atomic(&root.join(FILE), &hold)?;
		}
		Command::Release => match fs::remove_file(root.join(FILE)) {
			Ok(()) => storage::sync_dir(root)?,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
			Err(error) => return Err(error.into()),
		},
		Command::Show => {}
	}
	println!("{}", json!({"import_hold": current(root, now)?}));
	Ok(())
}

/// Wait until no hold is in force. `on_hold` runs once, and only if there is a wait.
pub(crate) async fn wait(
	root: &Path,
	mut shutdown: impl Future<Output = std::io::Result<()>> + Unpin,
	on_hold: impl AsyncFnOnce(&Hold) -> Result<()>,
) -> Result<()> {
	let Some(hold) = current(root, Utc::now())? else {
		return Ok(());
	};
	on_hold(&hold).await?;
	while current(root, Utc::now())?.is_some() {
		tokio::select! {
			biased;
			signal = &mut shutdown => {
				signal?;
				return Err(ImportInterrupted.into());
			}
			() = tokio::time::sleep(RECHECK) => {}
		}
	}
	eprintln!("The import hold ended");
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::{cell::Cell, future::pending};

	fn set(root: &Path, hours: u32) -> Result<()> {
		run(
			root,
			Command::Set {
				hours,
				reason: "compare first".into(),
			},
		)
	}

	#[test]
	fn a_hold_expires_and_can_be_released() -> Result<()> {
		let root = tempfile::tempdir()?;
		let root = root.path();
		let now = Utc::now();
		assert_eq!(current(root, now)?, None);
		run(root, Command::Release)?;

		set(root, 2)?;
		let hold = current(root, now)?.context("hold")?;
		assert_eq!(hold.reason, "compare first");
		assert_eq!(hold.until - hold.since, chrono::TimeDelta::hours(2));
		assert_eq!(current(root, hold.until)?, None);

		run(root, Command::Release)?;
		assert_eq!(current(root, now)?, None);
		Ok(())
	}

	#[tokio::test]
	async fn an_unreadable_hold_does_not_let_an_import_start() -> Result<()> {
		let root = tempfile::tempdir()?;
		fs::write(root.path().join(FILE), b"{")?;
		let waited = wait(root.path(), pending(), async |_| Ok(())).await;
		assert!(format!("{:#}", waited.unwrap_err()).contains(FILE));
		run(root.path(), Command::Release)?;
		wait(root.path(), pending(), async |_| Ok(())).await
	}

	#[tokio::test(start_paused = true)]
	async fn an_import_waits_for_the_release() -> Result<()> {
		let root = tempfile::tempdir()?;
		let root = root.path();
		let reports = Cell::new(0);
		let held = async |_: &Hold| {
			reports.set(reports.get() + 1);
			Ok(())
		};
		wait(root, pending(), held).await?;
		assert_eq!(reports.get(), 0, "nothing to wait for");

		set(root, 1)?;
		let waiting = wait(root, pending(), held);
		tokio::pin!(waiting);
		assert!(
			tokio::time::timeout(RECHECK * 10, &mut waiting)
				.await
				.is_err()
		);
		run(root, Command::Release)?;
		tokio::time::timeout(RECHECK * 2, waiting).await??;
		assert_eq!(reports.get(), 1);
		Ok(())
	}

	#[tokio::test]
	async fn a_signal_ends_the_wait_without_an_import() -> Result<()> {
		let root = tempfile::tempdir()?;
		set(root.path(), 1)?;
		let stopped = wait(root.path(), std::future::ready(Ok(())), async |_| Ok(())).await;
		assert!(crate::interrupt::import_interrupted(&stopped.unwrap_err()));
		assert!(current(root.path(), Utc::now())?.is_some());
		Ok(())
	}
}
