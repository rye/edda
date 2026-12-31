//! Capture that stops while the combined budget of spool and database is used up.
use crate::budget;
use anyhow::{Context, Result, ensure};
use edd_eddn::{retry::Outage, spool};
use edd_galaxy::storage_limit::{CONFIG_FILE, StorageLimit};
use std::{path::Path, time::Duration};

pub(crate) async fn guarded_listen(url: Option<String>, config: edd_eddn::Config) -> Result<()> {
	let mut signals = edd_eddn::ShutdownSignals::new()?;
	let root = config.spool_root.clone();
	let patience = config.storage_patience();
	// A refused lookup must not read as "no budget configured".
	let needs_budget = Outage::new("EDDN capture", patience)
		.retry(
			"reading the spool configuration",
			signals.recv(),
			async || {
				ensure!(
					spool::exists(&root)?,
					"there is no EDDN spool in {}; run `eddington galaxy init` for this root first",
					root.display()
				);
				let limit = StorageLimit::load(&root)?;
				Ok(limit.disk_floor.is_some()
					|| (url.is_some() && root.join(CONFIG_FILE).try_exists()?))
			},
		)
		.await?;
	let open = {
		let limits = config.limits();
		move |lock: &spool::CaptureLock| spool::Queue::open_locked(lock, limits)
	};
	let listener = edd_eddn::Listener::new(config)?.with_admission(move |admit| async move {
		let reader = async {
			admit.grant().await?;
			std::future::pending().await
		};
		if needs_budget {
			budgeted_capture(
				&root,
				url.as_deref(),
				Duration::from_secs(30),
				patience,
				reader,
			)
			.await
		} else {
			reader.await
		}
	});
	listener
		.controller()
		.until_shutdown(listener.run(open), async move || signals.recv().await)
		.await
}

/// Run `reader` while the combined budget admits capture. Inputs that cannot be
/// read for the moment are read again for up to `patience`. The spool itself checks free space before
/// every write meanwhile.
pub(crate) async fn budgeted_capture(
	root: &Path,
	url: Option<&str>,
	interval: Duration,
	patience: Duration,
	reader: impl Future<Output = Result<()>>,
) -> Result<()> {
	const READING: &str = "reading the combined budget";
	let mut outage =
		Outage::new("EDDN capture budget", patience).classify(budget::unreadable_for_now);
	// The caller stops the monitor by dropping it.
	let initial = outage
		.retry(READING, std::future::pending::<()>(), async || {
			budget::background_check(root, url).await
		})
		.await?;
	let monitor = async {
		let mut delay = budget::next_delay(&initial, interval);
		loop {
			tokio::time::sleep(delay).await;
			let r = outage
				.retry(READING, std::future::pending::<()>(), async || {
					budget::background_check(root, url).await
				})
				.await
				.context("combined budget")?;
			ensure!(
				r["mode"] == initial["mode"] && r["budget_mode"] == initial["budget_mode"],
				"capture budget mode changed during admission; operator restart required"
			);
			delay = budget::next_delay(&r, interval);
			eprintln!("The storage budget lets EDDN capture go on: {r}");
		}
	};
	// The caller owns the capture lifecycle after admission.
	tokio::select! { r = reader => r, r = monitor => r }
}
