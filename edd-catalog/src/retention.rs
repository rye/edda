//! Catalog-owned bounded SQL mutation ports. Runtime callers receive EXECUTE,
//! never direct mutation rights on permanent or retained catalog relations.
use anyhow::{Result, ensure};
use edd_domain::SystemId;
use serde::{Deserialize, Serialize};
use sqlx::{Connection, PgConnection, Postgres, Transaction, types::Json};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvictionTier {
	BodyDetails,
	BodyMaterials,
}
impl EvictionTier {
	/// The name in the database.
	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::BodyDetails => "body_details",
			Self::BodyMaterials => "body_materials",
		}
	}
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardReason {
	Pin,
	CommanderProtected,
	ActiveLease,
}
impl GuardReason {
	fn as_str(self) -> &'static str {
		match self {
			Self::Pin => "pin",
			Self::CommanderProtected => "commander_protected",
			Self::ActiveLease => "active_lease",
		}
	}
}
#[derive(Debug, Clone)]
pub struct SystemGuard {
	pub system_id: SystemId,
	pub reason: GuardReason,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct GuardSnapshot {
	pub revision: i64,
	pub catalog_generation: i64,
	pub policy_version: String,
	pub valid_until: String,
}
/// A saved plan. Nothing is removed until it is executed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvictionPlan {
	pub plan_id: Uuid,
	/// The plan can only be executed while the catalog has this generation.
	pub catalog_generation: i64,
	pub protection_revision: i64,
	pub policy_version: String,
	pub tier: EvictionTier,
	pub system_ids: Vec<SystemId>,
	/// Requested systems that the plan leaves alone.
	pub protected_system_ids: Vec<SystemId>,
	pub estimated_rows: i64,
	pub max_rows: i64,
	pub expires_at: String,
	pub dry_run: bool,
}
/// The result of an executed plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Eviction {
	pub plan_id: Uuid,
	/// The plan had been executed before, and this is what it did then.
	pub already_complete: bool,
	pub affected_rows: i64,
	pub catalog_generation: i64,
	/// Only given when this call executed the plan.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub permanent_identities_preserved: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanPrune {
	pub dry_run: bool,
	pub candidate_plan_ids: Vec<Uuid>,
	pub removed_plans: u32,
	pub minimum_age_seconds: u32,
	pub limit: u32,
}

async fn bounded(db: &mut PgConnection) -> Result<()> {
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *db)
		.await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut *db)
		.await?;
	Ok(())
}
/// Replaces the whole set of guards, which name the systems that eviction must keep.
///
/// Only for an operator or the owner of the cache. The runtime cache principal is
/// deliberately not granted this function: it certifies guards through the cache-owned
/// function that reads current pins/interest/leases itself.
///
/// # Errors
///
/// Returns an error if the guard projection or validity is out of range, the expected
/// generation or revision differs, or the database rejects the replacement.
pub async fn replace_guards(
	db: &mut PgConnection,
	expected_generation: i64,
	expected_revision: i64,
	policy_version: &str,
	valid_seconds: u32,
	guards: &[SystemGuard],
) -> Result<GuardSnapshot> {
	ensure!(
		guards.len() <= 100_000,
		"guard projection exceeds finite bound"
	);
	ensure!(
		(1..=300).contains(&valid_seconds),
		"invalid protection validity"
	);
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	bounded(&mut tx).await?;
	let ids = guards.iter().map(|g| g.system_id.get()).collect::<Vec<_>>();
	let reasons = guards.iter().map(|g| g.reason.as_str()).collect::<Vec<_>>();
	let Json(snapshot) =
		sqlx::query_scalar("SELECT edda_retention.replace_guards($1,$2,$3,$4,$5,$6)")
			.bind(expected_generation)
			.bind(expected_revision)
			.bind(policy_version)
			.bind(i32::try_from(valid_seconds)?)
			.bind(ids)
			.bind(reasons)
			.fetch_one(&mut *tx)
			.await?;
	tx.commit().await?;
	Ok(snapshot)
}
/// Reads the revision of the guards.
///
/// # Errors
///
/// Returns an error if the guard status cannot be read or contains an invalid revision.
pub async fn protection_revision(db: &mut PgConnection) -> Result<i64> {
	#[derive(Deserialize)]
	struct GuardStatus {
		revision: i64,
	}
	let Json(status): Json<GuardStatus> =
		sqlx::query_scalar("SELECT edda_retention.guard_status()")
			.fetch_one(db)
			.await?;
	Ok(status.revision)
}
/// Cross-owner invalidation remains inside the caller's transaction.
///
/// # Errors
///
/// Returns an error if the database rejects or cannot execute guard invalidation.
pub async fn invalidate_guards_in_transaction(tx: &mut Transaction<'_, Postgres>) -> Result<()> {
	sqlx::query("SELECT edda_retention.invalidate_guards()")
		.execute(&mut **tx)
		.await?;
	Ok(())
}
/// Saves a plan to evict the details of up to 100 systems.
///
/// # Errors
///
/// Returns an error if the system scope, row limit, or validity is out of range, or the
/// database rejects the plan.
pub async fn plan_eviction(
	db: &mut PgConnection,
	systems: &[SystemId],
	tier: EvictionTier,
	max_rows: u32,
	valid_for: Duration,
) -> Result<EvictionPlan> {
	ensure!(
		!systems.is_empty() && systems.len() <= 100,
		"eviction plan requires 1..100 systems"
	);
	ensure!(
		(1..=250_000).contains(&max_rows)
			&& (Duration::from_secs(1)..=Duration::from_mins(5)).contains(&valid_for),
		"invalid bounded eviction plan"
	);
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	bounded(&mut tx).await?;
	let Json(plan) = sqlx::query_scalar("SELECT edda_retention.plan_eviction($1,$2,$3,$4)")
		.bind(systems.iter().map(|s| s.get()).collect::<Vec<_>>())
		.bind(tier.as_str())
		.bind(i32::try_from(max_rows)?)
		.bind(i32::try_from(valid_for.as_secs())?)
		.fetch_one(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(plan)
}
/// Carries out a saved plan, if the catalog still has the expected generation.
///
/// # Errors
///
/// Returns an error if the generation fence fails, or the eviction fails in the database.
pub async fn execute_eviction(
	db: &mut PgConnection,
	plan_id: Uuid,
	expected_generation: i64,
) -> Result<Eviction> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	bounded(&mut tx).await?;
	let Json(eviction) =
		sqlx::query_scalar("SELECT edda_retention.execute_eviction(($1::text)::uuid,$2)")
			.bind(plan_id.to_string())
			.bind(expected_generation)
			.fetch_one(&mut *tx)
			.await?;
	tx.commit().await?;
	Ok(eviction)
}
/// What [`prune_plan_history`] would remove.
///
/// # Errors
///
/// Returns an error if the age or row limit is out of range, or the database query fails.
pub async fn prunable_plan_history(
	db: &mut PgConnection,
	min_age: Duration,
	limit: u32,
) -> Result<PlanPrune> {
	check_prune_bounds(min_age, limit)?;
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY")
		.execute(&mut *tx)
		.await?;
	let prune = prune_history(&mut tx, min_age, limit, true).await?;
	tx.commit().await?;
	Ok(prune)
}
/// Removes the history of eviction plans that are this old.
///
/// # Errors
///
/// Returns an error if the age or row limit is out of range, or the database query fails.
pub async fn prune_plan_history(
	db: &mut PgConnection,
	min_age: Duration,
	limit: u32,
) -> Result<PlanPrune> {
	check_prune_bounds(min_age, limit)?;
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	let prune = prune_history(&mut tx, min_age, limit, false).await?;
	tx.commit().await?;
	Ok(prune)
}
fn check_prune_bounds(min_age: Duration, limit: u32) -> Result<()> {
	ensure!(
		(Duration::from_hours(1)..=Duration::from_hours(30 * 24)).contains(&min_age)
			&& (1..=256).contains(&limit),
		"invalid bounded plan-history prune"
	);
	Ok(())
}
async fn prune_history(
	db: &mut PgConnection,
	min_age: Duration,
	limit: u32,
	dry_run: bool,
) -> Result<PlanPrune> {
	bounded(db).await?;
	let Json(prune) = sqlx::query_scalar("SELECT edda_retention.prune_plan_history($1,$2,$3)")
		.bind(i32::try_from(min_age.as_secs())?)
		.bind(i32::try_from(limit)?)
		.bind(dry_run)
		.fetch_one(db)
		.await?;
	Ok(prune)
}
