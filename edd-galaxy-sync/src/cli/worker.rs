use crate::{checkpoint, guard::ResourceGuard, patience::Patience, worker, write_timing};
use anyhow::Result;
use edd_eddn::{retention, retry};
use edd_galaxy::write_timing::observe;
use std::{path::Path, time::Duration};

#[derive(clap::Args)]
pub(crate) struct Args {
	/// End once everything that is captured so far is merged. Otherwise it waits for more.
	#[arg(long)]
	once: bool,
	/// Go back to the message with this number and merge from there again. It has to be in
	/// the spool still.
	#[arg(long)]
	replay_from: Option<u64>,
	/// Save the progress, `ack.json`, after this many messages. After a crash, the messages
	/// since then are merged again.
	#[arg(
		long,
		default_value_t = checkpoint::Policy::DEFAULT_RECORDS,
		value_parser = clap::value_parser!(u64).range(1..)
	)]
	pub(crate) checkpoint_records: u64,
	/// Save the progress after this many seconds of merging, if that comes first.
	#[arg(
		long,
		default_value_t = checkpoint::Policy::DEFAULT_INTERVAL_SECONDS,
		value_parser = clap::value_parser!(u64).range(1..)
	)]
	pub(crate) checkpoint_seconds: u64,
	/// Delete handled messages from the spool once they are this old (at least 3600).
	/// Above half the quota the oldest ones go earlier.
	#[arg(
		long,
		default_value_t = retention::DEFAULT_AGE_SECONDS,
		value_parser = clap::value_parser!(u64).range(retention::MIN_AGE_SECONDS..)
	)]
	retention_age_seconds: u64,
	/// Most bytes that captured messages may use in the spool. Give the same value as for
	/// `listen --queue-bytes`.
	#[arg(
		long,
		default_value_t = edd_eddn::DEFAULT_QUEUE_BYTES,
		value_parser = clap::value_parser!(u64).range(1..)
	)]
	queue_bytes: u64,
	/// Never delete handled messages automatically.
	#[arg(long)]
	no_retention: bool,
	/// Stop once spool storage has refused every attempt for this many
	/// seconds. No progress is saved meanwhile.
	#[arg(
		long,
		default_value_t = retry::DEFAULT_PATIENCE_SECONDS,
		value_parser = clap::value_parser!(u64).range(..=retry::MAX_PATIENCE_SECONDS)
	)]
	storage_retry_seconds: u64,
}

pub(super) async fn run(
	args: &Args,
	root: &Path,
	database_url: Option<&str>,
	guard: &ResourceGuard,
) -> Result<()> {
	// A finite drain leaves deletion to the long-running worker.
	let retention = (!args.once && !args.no_retention).then_some(retention::Policy {
		age_seconds: args.retention_age_seconds,
		quota_bytes: args.queue_bytes,
	});
	let (observer, publisher) = write_timing::start(root, database_url, "eddn", None);
	let result = observe(
		observer,
		worker::run(
			root,
			database_url,
			worker::Options {
				once: args.once,
				replay_from: args.replay_from,
				checkpoints: checkpoint::Policy {
					records: args.checkpoint_records,
					interval: Duration::from_secs(args.checkpoint_seconds),
				},
				retention,
				patience: Patience::new(
					Duration::from_secs(args.storage_retry_seconds),
					tokio::signal::ctrl_c(),
				),
			},
			guard,
		),
	)
	.await;
	publisher.finish().await;
	result
}
