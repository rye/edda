//! Decides which systems of the material catalog get details, and which of them can lose them.
//!
//! The material catalog has the systems, and for some of them the bodies and their materials.
//! These details take much space, so Eddington loads them where somebody is interested and can
//! remove them elsewhere. This crate keeps those decisions in the PostgreSQL schema
//! `edda_cache`. It asks for the work by adding jobs, and other crates carry the jobs out.
//!
//! # Terms
//!
//! - The **controller** is the program that runs this crate: `edd-cache-controller`.
//! - The **policy** ([`Policy`]) has the limits that an operator has set. There is one, and its
//!   [`commander_id`](Policy::commander_id) names the one commander that the controller follows.
//! - A **demand** asks for details about the systems in a sphere. Programs send demands with
//!   `edd-cache-client`. A demand is *active* until it reaches its end. Loading details is also
//!   called *hydration*, for example in
//!   [`HydrationSuggestion`](edd_domain::HydrationSuggestion).
//! - The **interest** ([`CoarseInterest`](edd_domain::CoarseInterest)) says roughly where the
//!   commander is. The API server makes it from the journal. An interest of another commander
//!   than that of the policy is refused.
//! - The **generation** of the interest is the ID of the data from which the API server made it.
//!   It stays the same when the server starts again. It changes, for example, with a newer
//!   parser of the journal. The controller then stops following until an operator agrees. The
//!   *catalog generation* is something else: a number that changes with the catalog.
//! - A **pin** marks a system that an operator wants to have and to keep.
//! - **Background work** loads details without a demand: for pinned systems and for systems
//!   around the commander.
//! - **Protected** systems keep their details: the pinned ones, those around the commander and
//!   those that a job is working on. A demand alone does not protect a system.
//! - **Eviction** removes the details of systems that are not protected. The systems themselves
//!   stay in the catalog.
//!
//! Several numbers make sure that a decision is still about what its maker saw:
//!
//! | Number | Changes with | Needed for |
//! |---|---|---|
//! | policy revision | each [`configure`] | [`configure`], [`reconcile_interest`] |
//! | interest revision | each change of the stored interest, and each newer interest of a generation that waits for review | [`reconcile_interest`] |
//! | catalog generation | changes of the catalog | [`execute_eviction`] |
//! | protection revision | each new protection | nothing that a caller passes |
//!
//! The [version](Policy::version) of a policy is only a name that the operator chooses.
//!
//! # How a demand is worked on
//!
//! 1. [`admit`] checks the demand against the policy and the free resources. The answer is a
//!    receipt. An accepted demand stores the policy, its end and the systems it covers.
//! 2. [`tick`] runs at regular intervals, by default every 5 seconds in the controller. It adds
//!    jobs for the systems of active demands that lack details.
//! 3. The jobs wait in the queue of [`edd_ingestion`]. A worker needs a prepared extract with the
//!    data, which an operator makes with `edd-importer` and registers. Nothing here downloads it.
//!    Without an extract the jobs wait until the demand ends.
//! 4. [`demand_status`] tells the caller how far the jobs are.
//! 5. When the demand ends, jobs that nobody else wants become `failed`. A job that a worker has
//!    already started can still finish. Loaded details stay until an eviction.
//!
//! # Following the commander
//!
//! The controller reads the interest from the API server before each tick and passes it to
//! [`update_interest`]. The tick then fills the area around the commander and renews the
//! protection.
//!
//! If the interest comes from another generation, the controller does not follow it by itself. It
//! keeps the old one, stops the background work, and nothing can be evicted. An operator reviews
//! the new interest and accepts it with [`reconcile_interest`].
//!
//! If the API server does not answer, the last interest stays in use. After some time it counts
//! as stale, and the work around it gets a lower priority.
//!
//! # Removing details
//!
//! Nothing is removed automatically. An operator makes a plan with [`plan_eviction`],
//! [`plan_watermark`] or [`select_watermark_plan`], and carries it out with
//! [`execute_eviction`]. The policy has to allow it. A plan ends after a minute, or earlier if the
//! protection it was made with ends. It is refused if the protection or the catalog has changed
//! since. Each [`tick`] renews the protection, which counts as a change. So a plan is only good
//! until the next tick of a running controller, by default for less than 5 seconds. Stop the
//! controller before you make the plan, or carry the plan out at once.
//!
//! # What is stored
//!
//! The policy, the interest, pins, demands and request counts are in the database, so a restart
//! of the controller loses nothing. The history of accepted generations stays.
//!
//! Ended demands stay until [`prune_demands`] removes them. The controller does not call it, so an
//! operator has to do so from time to time. When 8192 demands are stored, new ones are refused.
//!
//! The interest and the demands can show where a commander is or wants to go. Treat them as
//! private data. The reports of [`status`] and [`interest_reconciliations`] have no positions.
//!
//! # Getting started
//!
//! Call [`migrate`] once, then [`configure`] with a policy. The [`operator`] module has these
//! functions as commands, and the [`http`] module accepts demands over the network.
//!
//! New work also needs limits for the disk and the database, and a recent measurement of both.
//! This is the *resource policy* of [`edd_ingestion`], set with
//! [`configure_resource_policy`](edd_ingestion::configure_resource_policy) and measured with
//! [`observe_resources`](edd_ingestion::observe_resources). Without it demands are refused.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
mod config;
mod demand_status;
pub use config::{AuthScope, PIN_SCORE, Policy, interest_score};
pub use demand_status::demand_status;
mod resources;
mod watermark;
pub use watermark::{WatermarkSelection, select_watermark_plan};
mod store;
pub use resources::{plan_watermark, resource_readiness};
pub use store::{
	InterestReconciliation, Pause, Protection, Tick, admit, configure, execute_eviction,
	interest_reconciliations, plan_eviction, prunable_demands, prune_demands, read_policy,
	reconcile_interest, refresh_protection, set_pin, status, tick, update_interest,
};
pub mod http;
pub mod operator;
mod scan;
pub use scan::{FrozenScanSelection, ScanSphere, freeze_scan_selection};

const MIGRATION: &str = include_str!("../../migrations/0010_cache_policy.sql");
const SERVICE_MIGRATION: &str = include_str!("../../migrations/0014_cache_service_ports.sql");
const RECONCILIATION_MIGRATION: &str =
	include_str!("../../migrations/0016_cache_interest_reconciliation.sql");
const PENDING_GENERATION_MIGRATION: &str =
	include_str!("../../migrations/0019_cache_pending_generation.sql");
const RESOURCE_MIGRATION: &str = include_str!("../../migrations/0021_cache_resource_admission.sql");
const WATERMARK_MIGRATION: &str =
	include_str!("../../migrations/0033_cache_watermark_selection.sql");
/// Brings the schemas of the catalog, the ingestion and the cache up to date.
///
/// Repeating it changes nothing. It refuses to run if a migration that was applied earlier
/// differs from the one in this program.
///
/// # Errors
/// Returns an error if the cache schema migrations cannot be applied.
pub async fn migrate(db: &mut PgConnection) -> Result<()> {
	edd_ingestion::migrate(db).await?;
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	for (version, migration) in [
		(10, MIGRATION),
		(14, SERVICE_MIGRATION),
		(16, RECONCILIATION_MIGRATION),
		(19, PENDING_GENERATION_MIGRATION),
		(21, RESOURCE_MIGRATION),
		(33, WATERMARK_MIGRATION),
	] {
		let hash = digest(migration.as_bytes());
		let old: Option<String> =
			sqlx::query_scalar("SELECT sha256 FROM edda_catalog.schema_migration WHERE version=$1")
				.bind(version)
				.fetch_optional(&mut *tx)
				.await?;
		if let Some(old) = old {
			ensure!(old == hash, "applied cache migration differs from source");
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
pub(crate) fn digest(bytes: &[u8]) -> String {
	format!("{:x}", Sha256::digest(bytes))
}
pub(crate) async fn lock(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<()> {
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut **tx)
		.await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut **tx)
		.await?;
	sqlx::query("SET LOCAL TIME ZONE 'UTC'")
		.execute(&mut **tx)
		.await?;
	sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
		.execute(&mut **tx)
		.await?;
	Ok(())
}
