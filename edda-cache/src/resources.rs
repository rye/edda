//! Cache-owned reservation composition over the ingestion resource capability.
use anyhow::{Context, Result, ensure};
use edda_catalog::retention::EvictionTier;
use edda_domain::SystemId;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

pub(crate) fn allowed(receipt: &Value) -> Result<bool> {
	receipt["allowed"]
		.as_bool()
		.context("invalid resource admission receipt")
}
pub(crate) fn reason(receipt: &Value) -> Result<&str> {
	receipt["reason"]
		.as_str()
		.context("invalid resource admission reason")
}

/// Safe aggregate readiness; includes conservative already admitted cache intent
/// commitments and never installs policy or filesystem observations.
///
/// # Errors
/// Returns an error if resource admission cannot be measured or the reservation totals are
/// invalid.
pub async fn resource_readiness(db: &mut PgConnection) -> Result<Value> {
	gate(db, 0).await
}

/// Intent commitments deliberately remain in addition to pending ingestion work.
/// This can count a bound job twice; it is a conservative admission bound rather
/// than a physical storage measurement. Never trust a supplied free-space value.
pub(crate) async fn gate(db: &mut PgConnection, additional: u64) -> Result<Value> {
	ensure!(
		additional <= 4 * 1024 * 1024 * 1024,
		"additional cache reservation exceeds finite bound"
	);
	edda_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	crate::lock(&mut tx).await?;
	let existing:i64=sqlx::query_scalar("SELECT coalesce(sum((frozen_policy->>'max_job_bytes')::bigint*CASE WHEN cardinality(systems)=0 THEN (frozen_policy->>'max_scope_systems')::integer ELSE cardinality(systems) END),0)::bigint FROM edda_cache.demand WHERE state='active' AND expires_at>clock_timestamp()")
        .fetch_one(&mut *tx).await?;
	let background:i64=sqlx::query_scalar("SELECT (config->>'max_job_bytes')::bigint*(config->>'background_job_slots')::integer FROM edda_cache.policy WHERE singleton")
        .fetch_one(&mut *tx).await?;
	let additional = i64::try_from(additional).context("cache resource reservation overflow")?;
	let total = existing
		.checked_add(background)
		.and_then(|v| v.checked_add(additional))
		.context("cache resource reservation overflow")?;
	let total = u64::try_from(total).context("invalid cache resource reservation")?;
	let initial = edda_ingestion::resource_admission(&mut tx, 0, 0, 0).await?;
	let factor = initial["database_growth_factor"].as_u64().unwrap_or(1);
	ensure!(
		(1..=128).contains(&factor),
		"invalid resource database growth factor"
	);
	let growth = total
		.checked_mul(factor)
		.filter(|v| *v <= 1_099_511_627_776)
		.context("projected cache resource requirement exceeds finite bound")?;
	let mut receipt = edda_ingestion::resource_admission(&mut tx, growth, 0, total).await?;
	allowed(&receipt)?;
	reason(&receipt)?;
	receipt["cache_reserved_intent_bytes"] = json!(total);
	receipt["cache_intent_reservation_accounting"] =
		json!("conservative_in_addition_to_pending_work");
	tx.commit().await?;
	Ok(receipt)
}

/// Explicit bounded candidate set; saves a guarded dry-run, never executes it.
///
/// # Errors
/// Returns an error for invalid candidate bounds or if resource admission or plan creation
/// fails.
pub async fn plan_watermark(
	db: &mut PgConnection,
	systems: &[SystemId],
	tier: EvictionTier,
	max_rows: u32,
) -> Result<Value> {
	ensure!(
		!systems.is_empty() && systems.len() <= 100 && (1..=250_000).contains(&max_rows),
		"invalid bounded watermark plan"
	);
	let resources = gate(db, 0).await?;
	let target = resources["target_to_low_bytes"].as_u64();
	let high = resources["high_database_bytes"].as_u64();
	let bytes = resources["database_bytes"].as_u64();
	let latched = resources["pressure_latched"].as_bool().unwrap_or(false);
	let high_reached = bytes.zip(high).is_some_and(|(bytes, high)| bytes >= high);
	let Some(target) = target
		.filter(|v| *v > 0)
		.filter(|_| latched || high_reached)
	else {
		return Ok(
			json!({"status":"no_database_reclaim_target","resources":resources,"dry_run":true,"plan":null,"automatic_execution":false}),
		);
	};
	let plan = crate::plan_eviction(db, systems, tier, max_rows).await?;
	Ok(
		json!({"status":"planned","resources":resources,"target_to_low_bytes":target,"plan":plan,"dry_run":true,"automatic_execution":false,
        "physical_reclaim_bytes":null,"physical_reclaim_evidence":"row removal does not establish filesystem space recovery; require a new observation",
        "permanent_identities_preserved":true}),
	)
}
