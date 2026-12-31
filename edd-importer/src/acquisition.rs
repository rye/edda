//! Reserving disk space for the commands that write or register files.
//!
//! An operator sets a [`ResourcePolicy`](edd_ingestion::ResourcePolicy), and measures the
//! disk with [`observe_resources`](edd_ingestion::observe_resources). `eddington catalog
//! runtime` has commands for both. A command then calls [`connect`] and [`begin`], writes its
//! files below the staging root, moves the result below the source root, and releases the
//! reservation.
use anyhow::{Context, Result, ensure};
use clap::Args;
use edd_ingestion::AcquisitionReservation;
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
use std::{
	path::{Path, PathBuf},
	time::Duration,
};

/// Options for the disk space that a command reserves.
#[derive(Clone, Debug, Args)]
pub struct ResourceOptions {
	/// New directory for unfinished files, below the staging root of the resource policy.
	/// Required, except in development without measured resources.
	#[arg(long)]
	pub resource_staging_dir: Option<PathBuf>,
	/// Bytes to reserve for unfinished files, and as many for the result, up to 64 MiB. The
	/// policy can have a lower limit.
	#[arg(long, default_value_t = 64*1024*1024, value_parser = clap::value_parser!(u64).range(1..=67108864))]
	pub resource_bytes: u64,
	/// Seconds that the reservation lasts, from 1 to 300. The command fails if it takes
	/// longer and can't extend it.
	#[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u32).range(1..=300))]
	pub resource_seconds: u32,
	/// Work without a resource policy and without a reservation, for development.
	#[arg(long)]
	pub allow_unmeasured_resources_for_development: bool,
}
/// Connects to a database, with short timeouts for the checks of the resource policy.
///
/// `database` is its name. The other settings are from the environment, such as `PGHOST` and
/// `PGUSER`.
///
/// # Errors
///
/// Returns an error if the name is empty or that of a database which PostgreSQL itself
/// creates, such as `postgres`, or if there is no connection within 3 seconds.
pub async fn connect(database: &str) -> Result<PgConnection> {
	ensure!(
		!database.is_empty() && !["postgres", "template0", "template1"].contains(&database),
		"the database must be Eddington's own, not postgres, template0 or template1"
	);
	tokio::time::timeout(
		Duration::from_secs(3),
		PgConnection::connect_with(
			&PgConnectOptions::new()
				.database(database)
				.application_name("edd-acquisition")
				.options([
					("search_path", "pg_catalog,public"),
					("statement_timeout", "5000"),
					("lock_timeout", "2000"),
				]),
		),
	)
	.await
	.context("the database did not answer within 3 seconds")?
	.context("cannot connect to the database with the resource policy")
}
/// Reserves room for a command that will publish its result at `source`.
///
/// `source` is a new directory below the source root of the policy, not the file that the
/// command reads.
///
/// It prints the ID of the reservation to the standard error output. After success the caller
/// has to call [`finish_acquisition`](edd_ingestion::finish_acquisition). If the command
/// fails, the reservation stays, and blocks new work after it has run out. An operator then
/// has to look for files that were left behind, and release it.
///
/// # Errors
///
/// Returns an error if `options` has no staging directory, or for the reasons of
/// [`begin_acquisition`](edd_ingestion::begin_acquisition).
pub async fn begin(
	db: &mut PgConnection,
	options: &ResourceOptions,
	source: &Path,
) -> Result<AcquisitionReservation> {
	begin_with_budget(db, options, source, None).await
}
/// Like [`begin`], but with `overall_seconds` the reservation can be extended.
///
/// The caller then has to call [`renew_acquisition`](edd_ingestion::renew_acquisition) in
/// time. `None` is the same as [`begin`].
///
/// # Errors
///
/// Returns an error if `options` has no staging directory, or for the reasons of
/// [`begin_acquisition`](edd_ingestion::begin_acquisition) or
/// [`begin_renewable_acquisition`](edd_ingestion::begin_renewable_acquisition).
pub async fn begin_with_budget(
	db: &mut PgConnection,
	options: &ResourceOptions,
	source: &Path,
	overall_seconds: Option<u32>,
) -> Result<AcquisitionReservation> {
	let stage = options.resource_staging_dir.as_deref().context(
		"--resource-staging-dir is missing: name a new directory below the staging root \
		of the resource policy",
	)?;
	let guard = match overall_seconds {
		Some(overall) => {
			edd_ingestion::begin_renewable_acquisition(
				db,
				source,
				stage,
				options.resource_bytes,
				options.resource_seconds,
				overall,
			)
			.await?
		}
		None => {
			edd_ingestion::begin_acquisition(
				db,
				source,
				stage,
				options.resource_bytes,
				options.resource_seconds,
			)
			.await?
		}
	};
	eprintln!(
		"Reserved disk space for {} seconds: {bytes} bytes for unfinished files, and {bytes} bytes for the result. \
		 The reservation is {}. If the command fails, the reservation stays. Then look for files that were left behind, \
		 and release it with \"eddington catalog runtime resource-release\".",
		options.resource_seconds,
		guard.id(),
		bytes = options.resource_bytes
	);
	Ok(guard)
}
/// Says that a command works without a reservation, because an option for development allows it.
pub(crate) fn warn_unmeasured() {
	eprintln!(
		"warning: the disk space is neither checked nor reserved, because of --allow-unmeasured-resources-for-development"
	);
}
/// Checks that a reservation is still valid. Without one, there is nothing to check.
///
/// # Errors
///
/// Returns an error if the reservation has run out or was canceled.
pub fn check(guard: Option<&AcquisitionReservation>) -> Result<()> {
	if let Some(guard) = guard {
		guard.check_live()?;
	}
	Ok(())
}
