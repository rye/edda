use crate::capture::guarded_listen;
use anyhow::{Context, Result};
use clap::{ArgMatches, parser::ValueSource};
use edd_eddn::retry;
use std::path::{Path, PathBuf};

/// Why `listen` ended. Supervisors read the end of its log, and look there for
/// SQLite's "database is locked" to learn that another process blocks the queue.
#[derive(Debug)]
pub(super) struct CaptureStopped;

impl std::fmt::Display for CaptureStopped {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("EDDN capture stopped")
	}
}

#[derive(clap::Args)]
pub(crate) struct Args {
	/// Address of the EDDN relay.
	#[arg(long, default_value = edd_eddn::DEFAULT_ENDPOINT)]
	endpoint: String,
	/// Most bytes that captured messages may use in the spool. `worker` needs the same value.
	#[arg(long, default_value_t = edd_eddn::DEFAULT_QUEUE_BYTES)]
	queue_bytes: u64,
	/// Free bytes to leave on the volume of the root.
	#[arg(long, default_value_t = edd_eddn::DEFAULT_RESERVE_BYTES)]
	reserve_bytes: u64,
	/// Longest message to accept, in bytes, after it is unpacked.
	#[arg(long, default_value_t = edd_eddn::DEFAULT_MAX_RECORD_BYTES)]
	max_record_bytes: usize,
	/// Stop once storage has refused every attempt for this many seconds.
	/// Messages wait in memory meanwhile, and a crash loses them.
	#[arg(
		long,
		default_value_t = retry::DEFAULT_PATIENCE_SECONDS,
		value_parser = clap::value_parser!(u64).range(..=retry::MAX_PATIENCE_SECONDS)
	)]
	storage_retry_seconds: u64,
}

/// Settings of the shared file yield only to arguments of the command line, which
/// `matches` tells from the defaults in `args`.
pub(super) async fn run(
	args: Args,
	matches: &ArgMatches,
	root: PathBuf,
	database_url: Option<String>,
	config_file: Option<&Path>,
	no_config: bool,
) -> Result<()> {
	let (config, directory) = if no_config {
		None
	} else {
		edd_config::shared_application_table::<edd_eddn::Config>(
			"edd-galaxy-sync",
			"eddn",
			config_file,
		)?
	}
	.unwrap_or_default();
	let mut config = config.rebased(&directory);
	let listen = matches
		.subcommand_matches("listen")
		.expect("listen subcommand");
	let explicit = |name| listen.value_source(name) == Some(ValueSource::CommandLine);
	if matches.value_source("root") == Some(ValueSource::CommandLine)
		|| config.spool_root.as_os_str().is_empty()
	{
		config.spool_root = root;
	}
	if explicit("endpoint") {
		config.endpoint = args.endpoint;
	}
	if explicit("queue_bytes") {
		config.queue_bytes = args.queue_bytes;
	}
	if explicit("reserve_bytes") {
		config.reserve_bytes = args.reserve_bytes;
	}
	if explicit("max_record_bytes") {
		config.max_record_bytes = args.max_record_bytes;
	}
	if explicit("storage_retry_seconds") {
		config.storage_retry_seconds = args.storage_retry_seconds;
	}
	guarded_listen(database_url, config)
		.await
		.context(CaptureStopped)
}
