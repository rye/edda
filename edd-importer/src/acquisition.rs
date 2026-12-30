//! Operator application preflight. Source adapters and pure extraction have no SQL.
use anyhow::{Context, Result, ensure};
use clap::Args;
use edd_ingestion::AcquisitionReservation;
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
use std::{
	path::{Path, PathBuf},
	time::Duration,
};

#[derive(Clone, Debug, Args)]
pub struct ResourceOptions {
	/// New unpublished directory beneath the attested staging root.
	#[arg(long)]
	pub resource_staging_dir: Option<PathBuf>,
	/// Commitment for each source/staging target; policy may impose a lower cap.
	#[arg(long,default_value_t=64*1024*1024,value_parser=clap::value_parser!(u64).range(1..=67108864))]
	pub resource_bytes: u64,
	/// Short cooperative lease. Renewal requires an explicitly supported caller.
	#[arg(long,default_value_t=60,value_parser=clap::value_parser!(u32).range(1..=300))]
	pub resource_seconds: u32,
	/// Explicit isolated-development compatibility. No measured-resource guarantee.
	#[arg(long)]
	pub allow_unmeasured_resources_for_development: bool,
}
/// Connects to the database that admits acquisitions, with short timeouts.
///
/// # Errors
/// Returns an error if the database URL or connection is invalid.
pub async fn connect(database: &str) -> Result<PgConnection> {
	ensure!(
		!database.is_empty() && !["postgres", "template0", "template1"].contains(&database),
		"use a dedicated Eddington resource database"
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
	.context("resource connection deadline exceeded")?
	.context("connect to attested acquisition policy database")
}
/// Reserves resources for an acquisition that writes to `source`.
///
/// # Errors
/// Returns an error if the source options or database cannot establish a reservation.
pub async fn begin(
	db: &mut PgConnection,
	options: &ResourceOptions,
	source: &Path,
) -> Result<AcquisitionReservation> {
	begin_with_budget(db, options, source, None).await
}
/// Only callers that actively service renewal while awaiting workers may opt in.
///
/// # Errors
/// Returns an error if the options, source identity, or budget cannot establish a live
/// reservation.
pub async fn begin_with_budget(
	db: &mut PgConnection,
	options: &ResourceOptions,
	source: &Path,
	overall_seconds: Option<u32>,
) -> Result<AcquisitionReservation> {
	let stage=options.resource_staging_dir.as_deref().context("measured acquisition requires --resource-staging-dir beneath the configured staging root; isolated development requires explicit --allow-unmeasured-resources-for-development")?;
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
		"resource_acquisition reservation={} ttl_seconds={} reserved_bytes={} failure_retains_reservation=true",
		guard.id(),
		options.resource_seconds,
		options.resource_bytes
	);
	Ok(guard)
}
/// Checks that the reservation is still live, if there is one.
///
/// # Errors
/// Returns an error if the supplied reservation is no longer live.
pub fn check(guard: Option<&AcquisitionReservation>) -> Result<()> {
	if let Some(guard) = guard {
		guard.check_live()?;
	}
	Ok(())
}
