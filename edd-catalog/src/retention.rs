//! Eviction: deletes details of systems to save space, but not those that are still
//! needed.
//!
//! **A program should go through `edd-cache`**, which applies the policy of the operator.
//! Its `refresh_protection`, `plan_eviction` and `execute_eviction` are the three steps
//! below, each of which can fail without harm:
//!
//! 1. The *guards* say which systems must keep their details, and why. They are valid for
//!    a few minutes at most. `edd-cache` computes them from the pins, the position of the
//!    commander and the running imports. [`replace_guards`] sets them by hand.
//! 2. [`plan_eviction`] saves a plan for some systems. It leaves out guarded ones, and is
//!    refused if the guards are not valid.
//! 3. [`execute_eviction`] deletes what the plan says. It is refused if the catalog or
//!    the guards have changed since, or if the plan has expired.
//!
//! Names, identities and positions stay. Only the details of bodies go, and a new import
//! of the same extract brings them back.
//!
//! [`prune_plan_history`] removes old plans, because only 1,024 can be saved.
//!
//! A login needs only the right to run these database functions. It needs no right to
//! delete from the tables.
use anyhow::{Result, ensure};
use edd_domain::SystemId;
use serde::{Deserialize, Serialize};
use sqlx::{Connection, PgConnection, Postgres, Transaction, types::Json};
use std::time::Duration;
use uuid::Uuid;

/// Which details an eviction deletes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvictionTier {
	/// All details of bodies, with their materials.
	BodyDetails,
	/// Only the materials of bodies.
	BodyMaterials,
}
impl EvictionTier {
	/// The name in the database and in JSON.
	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::BodyDetails => "body_details",
			Self::BodyMaterials => "body_materials",
		}
	}
}
/// Why a system must keep its details.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardReason {
	/// Somebody pinned it.
	Pin,
	/// It is near the last known position of the commander.
	CommanderProtected,
	/// An import job is working on it.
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
/// One system that no eviction may touch.
///
/// A system can have several guards, with different reasons.
#[derive(Debug, Clone)]
pub struct SystemGuard {
	/// The number of the system in the catalog.
	pub system_id: SystemId,
	/// Why it is guarded.
	pub reason: GuardReason,
}
/// The guards that [`replace_guards`] has set.
#[derive(Debug, Serialize, Deserialize)]
pub struct GuardSnapshot {
	/// The new revision of the guards. See [`protection_revision`].
	pub revision: i64,
	/// The catalog generation that the guards were computed for.
	pub catalog_generation: i64,
	/// The name of the rules that chose the guards, as the caller gave it.
	pub policy_version: String,
	/// Until when the guards are valid, by the clock of the database.
	///
	/// It is PostgreSQL's text form of a time.
	pub valid_until: String,
}
/// A saved plan. Nothing is removed until it is executed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvictionPlan {
	/// The ID to pass to [`execute_eviction`].
	pub plan_id: Uuid,
	/// The catalog generation for which the plan is valid.
	///
	/// Pass it to [`execute_eviction`].
	pub catalog_generation: i64,
	/// The revision of the guards that the plan was made with.
	///
	/// The plan can't be executed after they change. See [`protection_revision`].
	pub protection_revision: i64,
	/// The [`GuardSnapshot::policy_version`] of those guards.
	pub policy_version: String,
	/// Which details would be deleted.
	pub tier: EvictionTier,
	/// The systems whose details would be deleted, in ascending order.
	///
	/// It is empty if all requested systems are guarded.
	pub system_ids: Vec<SystemId>,
	/// The requested systems that the plan leaves alone because they are guarded.
	pub protected_system_ids: Vec<SystemId>,
	/// How many rows the eviction would delete or change.
	pub estimated_rows: i64,
	/// The most rows that the eviction may touch, as requested.
	pub max_rows: i64,
	/// Until when the plan can be executed, by the clock of the database.
	///
	/// It is PostgreSQL's text form of a time, and never later than the guards are valid.
	pub expires_at: String,
	/// Always true, because a plan deletes nothing.
	pub dry_run: bool,
}
/// The result of an executed plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Eviction {
	/// The plan that was executed.
	pub plan_id: Uuid,
	/// Whether an earlier call had executed the plan. The other fields then say what it
	/// did.
	pub already_complete: bool,
	/// How many rows were deleted or changed.
	pub affected_rows: i64,
	/// The catalog generation after the eviction. It stays the same if there was nothing
	/// to do.
	pub catalog_generation: i64,
	/// True if this call executed the plan, and `None` if an earlier one had.
	///
	/// It states that names, identities and positions were kept.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub permanent_identities_preserved: Option<bool>,
}
/// Which old plans were or would be removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanPrune {
	/// Whether this only lists the plans, as [`prunable_plan_history`] does.
	pub dry_run: bool,
	/// The plans that are old enough, the oldest first.
	pub candidate_plan_ids: Vec<Uuid>,
	/// How many of them were removed.
	pub removed_plans: u32,
	/// The requested age in seconds.
	pub minimum_age_seconds: u32,
	/// The most plans that one call takes, as requested.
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
/// Replaces all guards by a new set.
///
/// `expected_generation` and `expected_revision` are the catalog generation and the
/// [`protection_revision`] from before the guards were computed. `policy_version` is a
/// name for the rules that chose them: up to 128 letters, digits, dots, hyphens and
/// underscores. The guards are valid for `valid_seconds`, from 1 to 300.
///
/// This is for an operator. The login of the cache is not allowed to call it, because it
/// could leave out a system. It uses a database function of `edd-cache` that computes the
/// guards itself.
///
/// # Errors
///
/// Returns an error if an argument is out of range, if there are more than 100,000
/// guards, if the generation or the revision has changed, or if the database fails.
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
/// Reads the revision of the guards, a number that grows with each change of them.
///
/// This starts no transaction.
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
/// Makes the guards invalid, so that nothing is evicted until there are new ones.
///
/// Call it in the transaction of a change that can make more systems worth keeping, for
/// example when a system is pinned or an import job starts.
///
/// # Errors
///
/// Returns an error if the database fails or the login has no right to do this.
pub async fn invalidate_guards_in_transaction(tx: &mut Transaction<'_, Postgres>) -> Result<()> {
	sqlx::query("SELECT edda_retention.invalidate_guards()")
		.execute(&mut **tx)
		.await?;
	Ok(())
}
/// Saves a plan to delete details of some systems. It deletes nothing itself.
///
/// `systems` has 1 to 100 systems, by their number in the catalog. For one that
/// [`resolve_system`](crate::read::resolve_system) found, that is
/// `SystemId::new(found.system_id)?`. The plan can be executed for `valid_for`, from one
/// second to five minutes, but not longer than the guards are valid. `max_rows`, up to
/// 250,000, limits how much the eviction may touch.
///
/// # Errors
///
/// Returns an error if an argument is out of range, a system is unknown, the guards are
/// not valid, the plan needs more rows than `max_rows`, 1,024 plans are saved already, or
/// the database fails.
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
/// Deletes what a saved plan says.
///
/// `expected_generation` is [`EvictionPlan::catalog_generation`]. It is safe to repeat a
/// call: if the plan was executed before, this returns what it did then.
///
/// # Errors
///
/// Returns an error if the plan is unknown, if it or its guards have expired, if the
/// catalog or the guards have changed since it was made, if `expected_generation` is
/// another one, or if the database fails. Nothing was deleted then.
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
/// Lists the plans that [`prune_plan_history`] would remove, and removes nothing.
///
/// # Errors
///
/// Returns an error if an argument is out of range, or if the database fails.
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
/// Removes old plans that were executed or have expired, the oldest first.
///
/// `min_age` is from one hour to 30 days, and `limit` from 1 to 256 plans.
///
/// # Errors
///
/// Returns an error if an argument is out of range, or if the database fails.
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
