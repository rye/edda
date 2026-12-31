//! Durable jobs that merge public data about systems and bodies into the material catalog.
//!
//! The *material catalog* is the database schema `edda_catalog`: systems, bodies and the raw
//! materials on them, for a chosen part of the galaxy. This crate decides what is merged into
//! it, when, and from which file. It keeps its own state in the schema `edda_ingestion`, so
//! work goes on after a crash or a restart.
//!
//! # How data gets into the database
//!
//! There are two separate stores:
//!
//! | Schema | Content | The way there |
//! | --- | --- | --- |
//! | `edda_catalog` | A chosen part of the galaxy | One of the three ways below |
//! | `galaxy` | All reported systems, as far as they were imported | `edd-galaxy-sync` follows the published dumps and live messages |
//!
//! These are the ways into `edda_catalog`:
//!
//! - **The queue of this crate:** `edd-importer` writes an extract in the format of
//!   `edd-prepared-source`. A job here says which of its systems are wanted, and `edd-catalog`
//!   merges them.
//! - **A [`broad`] scan:** it merges one Spansh file part by part, without a job. It makes a
//!   small temporary extract of each part itself.
//! - **`eddington catalog load`:** it merges a whole extract at once, and does not use this
//!   crate.
//!
//! This crate does not write the schema `galaxy`, and downloads nothing. No program gets the
//! data for a job by itself. If no registered extract has all that a job wants, the job waits
//! until a person makes one with `eddington import` or `region-prepare` and registers it.
//!
//! # Terms
//!
//! - A *source* is a prepared extract that was registered here. Its files stay where they
//!   are. The database has only their path, their manifest and a list of what they have. The
//!   file of the provider that the extract was made from is called the *source file*.
//! - A *job* asks for a set of up to 64 systems and a [`DetailTier`](edd_domain::DetailTier).
//!   There is one job per set and tier, and further requests for the same join it.
//! - A *lease* gives a job to one worker for a limited time. A worker that crashes loses its
//!   lease when that time is over, and another attempt can begin. At most two jobs of a
//!   database are leased at a time, so more workers don't help.
//! - A *fence* is a number that goes up each time a job or a run changes hands. Whoever comes
//!   with an old number is refused, so a worker that was only slow can't publish late. For a
//!   reservation it counts the renewals.
//! - An *interest* is somebody who wants a job done until a certain time. See
//!   [`enqueue_interest`].
//! - *Admission* is the check of disk space and database size before new work. See
//!   [`ResourcePolicy`].
//!
//! Times and deadlines are by the clock of the database, except where a function says
//! otherwise.
//!
//! # The states of a job
//!
//! A job goes from `queued` to `leased` to `complete`. These are the other
//! [states](edd_domain::WorkState):
//!
//! - `waiting_for_source`: no source has all that the job wants.
//! - `retry_wait`: an attempt failed, and the next one comes after a pause.
//! - `failed`: it has no attempts or no time left, or nobody wants it any more.
//!
//! A job that is complete or failed usually stays so when the same request comes again. A
//! request that asks for more starts it over. See [`Request`].
//!
//! # Import an extract
//!
//! 1. [`migrate`] creates or updates the schemas.
//! 2. [`register_prepared_source`] makes an extract known.
//! 3. [`enqueue`] or [`enqueue_interest`] asks for systems. This can also come first: a job
//!    waits until there is a source that has all it wants.
//! 4. A worker calls [`run_one`] in a loop. Each call takes at most one job, checks the files
//!    of its source again, and merges the wanted systems in one transaction. [`claim`],
//!    [`finish`] and [`retry`] are the single steps of it.
//!
//! ```no_run
//! use edd_ingestion::{Request, WorkOutcome};
//! use edd_prepared_source::PreparedSource;
//!
//! # async fn import(db: &mut sqlx::PgConnection) -> anyhow::Result<()> {
//! let source = PreparedSource::inspect("sources/extract-1".as_ref())?;
//! edd_ingestion::register_prepared_source(db, &source).await?;
//!
//! let request: Request = serde_json::from_str(r#"{
//!     "systems": ["10477373803"], "tier": "body_materials",
//!     "priority": 50, "reasons": ["example"], "policy_version": "example-1",
//!     "required_generation": 0, "required_revision": 1, "required_observed_after": null,
//!     "retry_seconds": 3600, "max_attempts": 2, "max_bytes": 1048576, "max_bodies": 100
//! }"#)?;
//! edd_ingestion::enqueue(db, &request).await?;
//!
//! loop {
//!     match edd_ingestion::run_one(db, "worker-1").await? {
//!         WorkOutcome::Complete(work) => {
//!             println!("{} merged {} systems", work.job_id, work.checkpoint.merged_systems);
//!         }
//!         WorkOutcome::Stopped(work) => eprintln!("{}: {}", work.job_id, work.error_code),
//!         // There is nothing to do now. A service would wait and then ask again.
//!         WorkOutcome::Idle | WorkOutcome::ResourcePaused(_) => break,
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! A job is merged as a whole or not at all, and an attempt that fails starts over. Only a
//! [`broad`] scan can go on in the middle of a file.
//!
//! # Scan a whole file
//!
//! The module [`broad`] keeps the progress of a run over one Spansh file of up to 1 GiB. Such
//! a run adds the name and position of each system in the file to the catalog, and the bodies
//! of a chosen part of them. `edd-importer` reads the file.
//!
//! # Limit the space
//!
//! An operator can set limits for the disk and the database with
//! [`configure_resource_policy`]. Then [`observe_resources`] measures, and
//! [`begin_acquisition`] reserves room before a program writes files.
//!
//! What happens without a policy, or when the last measurement is too old, depends on the
//! login. A restricted one, as workers should have, can't register a new source, add a job or
//! begin one. For the owner of the database, the queue does not check the limits. Reservations
//! are refused for every login.
//!
//! The policy counts the whole database, so also the schema `galaxy` if it is in the same one.
//! The programs that fill `galaxy` have limits of their own, and do not know this policy.
//!
//! # Limits that count finished work
//!
//! The database holds at most 8,192 jobs, 128 attempts of each, 4,096 sources with 4 GiB
//! together, and 128 runs of [`broad`]. Finished ones count too, and so do missing sources,
//! because nothing here deletes them. At the limit, new ones are refused. Requests can still
//! join a job that exists.
//!
//! No command makes room. The owner of the database has to delete old rows of the schema
//! `edda_ingestion` with SQL, first those that refer to a job or source, and then the job or
//! source itself.
//!
//! # What an operator has to provide
//!
//! - A PostgreSQL database, and for [`migrate`] a login that may create schemas in it.
//! - The files of the registered sources, for as long as jobs may need them. Nothing here
//!   deletes files. Before you remove some, call [`mark_source_missing`].
//! - For measured resources: a policy, and PostgreSQL on the same Unix machine and volume.
//!
//! The module [`operator`] has most of this as commands for a command line.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
mod source;
pub use source::{
	SourceRegistration, mark_source_missing, register_prepared_source,
	register_prepared_source_guarded,
};
pub mod broad;
pub mod broad_restore;
mod interest;
mod resources;
mod restore;
pub use resources::{
	AcquisitionReservation, HostIdentity, Measured, RegisteredSources, Renewal, ResourceAdmission,
	ResourceGrowth, ResourcePolicy, ResourceReservation, begin_acquisition,
	begin_renewable_acquisition, configure_resource_policy, finish_acquisition,
	local_resource_identity, observe_resources, registered_resource_summary, release_resources,
	renew_acquisition, require_measured_source, require_measured_source_file, reserve_resources,
	resource_admission, resource_reservations, validate_acquisition,
};
pub use restore::{SourceReadiness, quiesce_restored_sources, restore_source_readiness};
pub mod operator;
mod work;
mod work_outcome;
pub use interest::{
	InterestReceipt, active_lease_systems, enqueue_interest, retain_interest_jobs,
	withdraw_interest, withdraw_interests, work_states,
};
pub use work::{
	Lease, Request, claim, enqueue, finish, retry, run_one, run_one_with_lease, status,
};
pub use work_outcome::{CompletedWork, Enqueued, StoppedState, StoppedWork, WorkOutcome};

const MIGRATION: &str = include_str!("../../migrations/0008_public_ingestion.sql");
const INTEREST_MIGRATION: &str = include_str!("../../migrations/0009_ingestion_interests.sql");
const SERVICE_MIGRATION: &str = include_str!("../../migrations/0013_ingestion_service_ports.sql");
const IMPORT_CAPABILITY_MIGRATION: &str =
	include_str!("../../migrations/0018_ingestion_import_capabilities.sql");
const RESOURCE_MIGRATION: &str = include_str!("../../migrations/0020_resource_admission.sql");
const BROAD_MIGRATION: &str = include_str!("../../migrations/0022_broad_scan_progress.sql");
const BROAD_RESTORE_MIGRATION: &str =
	include_str!("../../migrations/0026_broad_restore_review.sql");
const RENEWAL_MIGRATION: &str = include_str!("../../migrations/0029_acquisition_renewal.sql");
const QUARANTINE_MIGRATION: &str =
	include_str!("../../migrations/0034_source_record_quarantine.sql");
/// Creates or updates the schemas of the catalog and of this crate.
///
/// It can be called at each start: migrations that were applied before are skipped.
///
/// # Errors
///
/// Returns an error if a migration fails, or if an applied migration differs from the one in
/// this version of the program.
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
	edd_catalog::migrate(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
		.execute(&mut *tx)
		.await?;
	for (version, migration) in [
		(8, MIGRATION),
		(9, INTEREST_MIGRATION),
		(13, SERVICE_MIGRATION),
		(18, IMPORT_CAPABILITY_MIGRATION),
		(20, RESOURCE_MIGRATION),
		(22, BROAD_MIGRATION),
		(26, BROAD_RESTORE_MIGRATION),
		(29, RENEWAL_MIGRATION),
		(34, QUARANTINE_MIGRATION),
	] {
		let hash = digest(migration.as_bytes());
		let old: Option<String> =
			sqlx::query_scalar("SELECT sha256 FROM edda_catalog.schema_migration WHERE version=$1")
				.bind(version)
				.fetch_optional(&mut *tx)
				.await?;
		if let Some(old) = old {
			ensure!(
				old == hash,
				"ingestion migration differs from applied schema"
			);
		} else {
			sqlx::raw_sql(migration).execute(&mut *tx).await?;
			sqlx::query("INSERT INTO edda_catalog.schema_migration VALUES($1,$2)")
				.bind(version)
				.bind(hash)
				.execute(&mut *tx)
				.await?;
		}
	}
	tx.commit().await?;
	Ok(())
}
fn digest(bytes: &[u8]) -> String {
	format!("{:x}", Sha256::digest(bytes))
}
fn code(value: &str, max: usize) -> Result<()> {
	ensure!(
		!value.is_empty()
			&& value.len() <= max
			&& value
				.bytes()
				.all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
		"invalid bounded operational code"
	);
	Ok(())
}
pub(crate) async fn lock(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<()> {
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut **tx)
		.await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut **tx)
		.await?;
	sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
		.execute(&mut **tx)
		.await?;
	Ok(())
}
