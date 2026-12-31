//! Cache-owned reservation composition over the ingestion resource capability.
use anyhow::{Context, Result, ensure};
use edd_catalog::retention::EvictionTier;
use edd_domain::SystemId;
use edd_ingestion::ResourceAdmission;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

/// Checks whether the database and the disks have room for new work.
///
/// What active demands and background work have reserved is counted as used, in addition to the
/// jobs that wait. Some work can therefore count twice, so the answer is on the safe side. The
/// report has totals only and names no system.
///
/// # Errors
/// Returns an error if resource admission cannot be measured or the reservation totals are
/// invalid.
pub async fn resource_readiness(db: &mut PgConnection) -> Result<ResourceAdmission> {
	gate(db, 0).await
}

/// Intent commitments deliberately remain in addition to pending ingestion work.
/// This can count a bound job twice; it is a conservative admission bound rather
/// than a physical storage measurement. Never trust a supplied free-space value.
pub(crate) async fn gate(db: &mut PgConnection, additional: u64) -> Result<ResourceAdmission> {
	ensure!(
		additional <= 4 * 1024 * 1024 * 1024,
		"additional cache reservation exceeds finite bound"
	);
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	crate::lock(&mut tx).await?;
	let existing: i64 = sqlx::query_scalar(
		"SELECT coalesce(sum((frozen_policy->>'max_job_bytes')::bigint*CASE WHEN \
		cardinality(systems)=0 THEN (frozen_policy->>'max_scope_systems')::integer ELSE \
		cardinality(systems) END),0)::bigint FROM edda_cache.demand \
		WHERE state='active' AND expires_at>clock_timestamp()",
	)
	.fetch_one(&mut *tx)
	.await?;
	let background: i64 = sqlx::query_scalar(
		"SELECT \
		(config->>'max_job_bytes')::bigint*(config->>'background_job_slots')::integer \
		FROM edda_cache.policy WHERE singleton",
	)
	.fetch_one(&mut *tx)
	.await?;
	let additional = i64::try_from(additional).context("cache resource reservation overflow")?;
	let total = existing
		.checked_add(background)
		.and_then(|v| v.checked_add(additional))
		.context("cache resource reservation overflow")?;
	let total = u64::try_from(total).context("invalid cache resource reservation")?;
	let factor =
		edd_ingestion::resource_admission(&mut tx, edd_ingestion::ResourceGrowth::default())
			.await?
			.growth_factor()?;
	let growth = total
		.checked_mul(factor)
		.filter(|v| *v <= 1_099_511_627_776)
		.context("projected cache resource requirement exceeds finite bound")?;
	let mut receipt = edd_ingestion::resource_admission(
		&mut tx,
		edd_ingestion::ResourceGrowth {
			database_bytes: growth,
			staging_bytes: total,
			..Default::default()
		},
	)
	.await?;
	receipt
		.details
		.insert("cache_reserved_intent_bytes".into(), json!(total));
	receipt.details.insert(
		"cache_intent_reservation_accounting".into(),
		json!("conservative_in_addition_to_pending_work"),
	);
	tx.commit().await?;
	Ok(receipt)
}

/// Plans the eviction of the given systems if the database is too large.
///
/// It is too large if it has reached the upper mark of the
/// [resource policy](edd_ingestion::ResourcePolicy), or if it reached it earlier and has not come
/// down to the lower mark since. Then this makes a plan like
/// [`plan_eviction`](crate::plan_eviction). It never carries the plan out.
///
/// Takes 1 to 100 systems and at most 250000 rows. Returns JSON whose `status` is `planned` or
/// `no_database_reclaim_target`.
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
	let latched = resources.pressure_latched.known() == Some(&true);
	let high_reached = resources
		.database_bytes
		.zip(resources.high_database_bytes)
		.is_some_and(|(bytes, high)| bytes >= high);
	let Some(target) = resources
		.target_to_low_bytes
		.filter(|v| *v > 0)
		.filter(|_| latched || high_reached)
	else {
		return Ok(json!({
			"status":"no_database_reclaim_target",
			"resources":resources,
			"dry_run":true,
			"plan":null,
			"automatic_execution":false
		}));
	};
	let plan = crate::plan_eviction(db, systems, tier, max_rows).await?;
	Ok(
		json!({"status":"planned","resources":resources,"target_to_low_bytes":target,"plan":plan,"dry_run":true,"automatic_execution":false,
        "physical_reclaim_bytes":null,"physical_reclaim_evidence":"row removal does not establish filesystem space recovery; require a new observation",
        "permanent_identities_preserved":true}),
	)
}
