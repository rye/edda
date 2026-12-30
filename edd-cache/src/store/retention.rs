//! Pins, protection and guarded eviction.
use super::{
	Connection, Deserialize, EvictionTier, PgConnection, Result, Serialize, SystemId, ensure, lock,
	read_policy, retention,
};
use edd_catalog::retention::{Eviction, EvictionPlan};
use sqlx::types::Json;
use std::time::Duration;
use uuid::Uuid;
/// Pins a system or removes its pin, and returns whether that changed anything.
///
/// A pinned system gets details first in the background work, and an eviction leaves it alone. A
/// change ends the current protection, and the next refresh sets it again.
///
/// # Errors
/// Returns an error if the pin cannot be updated, including when the pin limit is reached.
pub async fn set_pin(db: &mut PgConnection, system: SystemId, pinned: bool) -> Result<bool> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	lock(&mut tx).await?;
	let (policy, _) = read_policy(&mut tx).await?;
	let changed = if pinned {
		let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_cache.pin")
			.fetch_one(&mut *tx)
			.await?;
		let exists: bool =
			sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_cache.pin WHERE system_id=$1)")
				.bind(system.get())
				.fetch_one(&mut *tx)
				.await?;
		ensure!(
			exists || count < i64::from(policy.max_pins),
			"pin budget exhausted"
		);
		sqlx::query("INSERT INTO edda_cache.pin(system_id) VALUES($1) ON CONFLICT DO NOTHING")
			.bind(system.get())
			.execute(&mut *tx)
			.await?
			.rows_affected()
			> 0
	} else {
		sqlx::query("DELETE FROM edda_cache.pin WHERE system_id=$1")
			.bind(system.get())
			.execute(&mut *tx)
			.await?
			.rows_affected()
			> 0
	};
	if changed {
		retention::invalidate_guards_in_transaction(&mut tx).await?;
	}
	tx.commit().await?;
	Ok(changed)
}
/// Which systems an eviction must keep, as numbers.
///
/// If [`complete`](Self::complete) is `false`, only [`reason`](Self::reason) is set. One system
/// can count in several groups, for example as pinned and as near the commander.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Protection {
	/// Whether the protection is known. Without it nothing can be evicted.
	pub complete: bool,
	/// Why it is not complete, for example `interest_generation_reconciliation_required`.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub reason: Option<String>,
	/// The number of this protection. A plan is only good for the protection it was made with.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub protection_revision: Option<i64>,
	/// The state of the catalog that this protection belongs to.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub catalog_generation: Option<i64>,
	/// How many systems are protected, each counted once.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub guarded_systems: Option<u32>,
	/// How many systems are pinned.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub pinned_systems: Option<u32>,
	/// How many systems lie within the protected radius around the commander.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub commander_protected_systems: Option<u32>,
	/// How many systems a job is working on now.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub active_lease_systems: Option<u32>,
	/// When this protection ends, by the clock of the database in UTC.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub valid_until: Option<String>,
}
/// Finds the systems that an eviction must keep, and protects them for a short time.
///
/// The [policy](crate::Policy::protection_ttl_seconds) says for how long. If an operator has to
/// accept a new generation of the interest first, the result is not complete.
///
/// # Errors
/// Returns an error if the database cannot refresh the protection set. For example, the
/// commander's position is unknown, or more than 100000 systems lie around it.
pub async fn refresh_protection(db: &mut PgConnection) -> Result<Protection> {
	let Json(protection) = sqlx::query_scalar("SELECT edda_cache.refresh_protection()")
		.fetch_one(db)
		.await?;
	Ok(protection)
}
/// Renews the protection, and plans the eviction of details of some systems.
///
/// The plan is saved. It ends after one minute, or together with the protection if that is
/// earlier. It removes nothing until [`execute_eviction`] carries it out. The tier says whether
/// only materials go or all details of the bodies.
///
/// # Errors
/// Returns an error if protection cannot be refreshed or the database refuses the plan.
pub async fn plan_eviction(
	db: &mut PgConnection,
	systems: &[SystemId],
	tier: EvictionTier,
	max_rows: u32,
) -> Result<EvictionPlan> {
	refresh_protection(db).await?;
	retention::plan_eviction(db, systems, tier, max_rows, Duration::from_mins(1)).await
}
/// Carries out a saved plan, if the policy allows eviction.
///
/// `generation` is the catalog generation from the plan. If the catalog or the protection has
/// changed since, the plan is refused. Each [`tick`](crate::tick) changes the protection.
///
/// A plan that was already carried out returns its result again.
///
/// Removing rows does not make files smaller at once, so measure the free space again afterwards.
///
/// # Errors
/// Returns an error if the policy forbids eviction, or the plan fails its execution checks.
pub async fn execute_eviction(
	db: &mut PgConnection,
	plan: Uuid,
	generation: i64,
) -> Result<Eviction> {
	let (policy, _) = read_policy(db).await?;
	ensure!(
		policy.allow_eviction,
		"cache eviction is disabled by policy"
	);
	let Json(eviction) =
		sqlx::query_scalar("SELECT edda_cache.execute_saved_plan(($1::text)::uuid,$2)")
			.bind(plan.to_string())
			.bind(generation)
			.fetch_one(db)
			.await?;
	Ok(eviction)
}
