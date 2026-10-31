//! Bounded controller ticks and operator status.
use super::*;
pub async fn tick(db: &mut PgConnection) -> Result<Value> {
    edda_pg_session::ensure_typed_or_idle_connection(db).await?;
    let mut tx = db.begin().await?;
    lock(&mut tx).await?;
    let (policy, _) = read_policy(&mut tx).await?;
    let expired = expire(&mut tx).await?;
    let pending: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_cache.interest WHERE commander_id=$1 AND pending_generation IS NOT NULL)")
        .bind(policy.commander_id.as_str()).fetch_one(&mut *tx).await?;
    let resources = crate::resources::gate(&mut tx, 0).await?;
    if !crate::resources::allowed(&resources)? {
        let deferred=sqlx::query("UPDATE edda_cache.demand SET phase='budget_deferred',checked_at=clock_timestamp() WHERE state='active' AND expires_at>clock_timestamp()")
            .execute(&mut *tx).await?.rows_affected();
        sqlx::query("SELECT edda_cache.set_background_work('{}'::numeric[])")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let protection = refresh_protection(db).await?;
        return Ok(
            json!({"status":if pending {"reconciliation_required"}else{"resource_deferred"},"hydration_deferred":true,"resources":resources,"expired_demands":expired,"checked_demands":0,"deferred_demands":deferred,"background_jobs":0,"protection":protection}),
        );
    }
    let ids:Vec<String>=sqlx::query_scalar("SELECT id FROM edda_cache.demand WHERE state='active' AND expires_at>clock_timestamp() ORDER BY checked_at,id LIMIT 32").fetch_all(&mut *tx).await?;
    for id in &ids {
        reconcile_demand(&mut tx, id).await?;
    }
    if pending {
        // Withdraw old background interests; explicit bounded demands remain
        // independent of the private generation under operator review.
        sqlx::query("SELECT edda_cache.set_background_work('{}'::numeric[])")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let protection = refresh_protection(db).await?;
        return Ok(
            json!({"status":"reconciliation_required","resources":resources,"expired_demands":expired,"checked_demands":ids.len(),"background_jobs":0,"protection":protection}),
        );
    }
    // Background work has its own fixed reservation inside the global budget.
    // No new public identity is inferred from a private center.
    let mut ranked: BTreeMap<SystemAddress, Priority> = BTreeMap::new();
    let mut protected_gap_count = 0;
    let mut interest_stale = None;
    let pins: Vec<i64> =
        sqlx::query_scalar("SELECT system_id FROM edda_cache.pin ORDER BY system_id LIMIT 4097")
            .fetch_all(&mut *tx)
            .await?;
    ensure!(
        pins.len() <= policy.max_pins as usize,
        "pins exceed policy bound"
    );
    for address in cache_data::addresses_for_ids(
        &mut tx,
        &pins
            .into_iter()
            .map(SystemId::new)
            .collect::<Result<Vec<_>>>()?,
    )
    .await?
    {
        ranked.insert(
            address,
            priority(true, false, None, false, policy.protected_radius_ly),
        );
    }
    if let Some(value) = interest(&mut tx, &policy).await? {
        let is_stale = stale(&value, &policy);
        interest_stale = Some(is_stale);
        if let Some(center) = value.confirmed_position {
            let (systems, truncated) = cache_data::gaps_within(
                &mut tx,
                center,
                policy.protected_radius_ly,
                DetailTier::BodyMaterials,
                policy.minimum_normalizer_revision,
                policy.max_scope_systems,
            )
            .await?;
            // Priority admission may be partial; guard projection never is.
            protected_gap_count = systems.iter().filter(|s| s.needs_work).count();
            for s in systems.into_iter().filter(|s| s.needs_work) {
                ranked.entry(s.address).or_insert_with(|| {
                    priority(
                        false,
                        false,
                        s.position.map(|p| p.distance_ly(center)),
                        is_stale,
                        policy.protected_radius_ly,
                    )
                });
            }
            if truncated {
                protected_gap_count += 1;
            }
        }
    }
    let mut ranked = ranked.into_iter().collect::<Vec<_>>();
    ranked.sort_by(|a, b| b.1.score.cmp(&a.1.score).then(a.0.cmp(&b.0)));
    ranked.truncate(policy.background_job_slots as usize);
    let background: Value =
        sqlx::query_scalar("SELECT edda_cache.set_background_work(($1::text[])::numeric[])")
            .bind(
                ranked
                    .iter()
                    .map(|(address, _)| address.to_string())
                    .collect::<Vec<_>>(),
            )
            .fetch_one(&mut *tx)
            .await?;
    let background_count = background["count"]
        .as_u64()
        .context("invalid background work receipt")?;
    tx.commit().await?;
    let protection = refresh_protection(db).await?;
    Ok(
        json!({"resources":resources,"expired_demands":expired,"checked_demands":ids.len(),"background_jobs":background_count,"protected_gaps_lower_bound":protected_gap_count,"interest_stale":interest_stale,"protection":protection}),
    )
}
pub async fn status(db: &mut PgConnection) -> Result<Value> {
    edda_pg_session::ensure_typed_or_idle_connection(db).await?;
    let mut tx = db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout='5s'")
        .execute(&mut *tx)
        .await?;
    let configured: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_cache.policy WHERE singleton)")
            .fetch_one(&mut *tx)
            .await?;
    if !configured {
        let generation = edda_catalog::catalog_generation(&mut tx).await?;
        tx.commit().await?;
        return Ok(
            json!({"status":"unconfigured","ready":false,"eviction_enabled":false,"catalog_generation":generation,"reason":"finite_cache_policy_required"}),
        );
    }
    let (policy, revision) = read_policy(&mut tx).await?;
    let resources = crate::resources::gate(&mut tx, 0).await?;
    let totals=sqlx::query("SELECT count(*) AS history,count(*) FILTER(WHERE state='active' AND expires_at>clock_timestamp()) AS active,coalesce(sum(reserved_bytes) FILTER(WHERE state='active' AND expires_at>clock_timestamp()),0)::bigint AS reserved FROM edda_cache.demand").fetch_one(&mut *tx).await?;
    let pins: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_cache.pin")
        .fetch_one(&mut *tx)
        .await?;
    let value = interest(&mut tx, &policy).await?;
    let interest_revision: Option<i64> =
        sqlx::query_scalar("SELECT revision FROM edda_cache.interest WHERE commander_id=$1")
            .bind(policy.commander_id.as_str())
            .fetch_optional(&mut *tx)
            .await?;
    let pending: Option<Value> = sqlx::query_scalar("SELECT CASE WHEN pending_generation IS NOT NULL THEN jsonb_build_object('source_generation',pending_generation,'source_revision',pending_source_revision::text,'detected_at',pending_detected_at::text) ELSE NULL END FROM edda_cache.interest WHERE commander_id=$1")
        .bind(policy.commander_id.as_str()).fetch_optional(&mut *tx).await?.flatten();
    let result = json!({"status":if pending.is_some(){"reconciliation_required"}else{"configured"},"resources":resources,"admission_ready":crate::resources::allowed(&resources)?,"reconciliation_required":pending.is_some(),"pending_generation":pending,"policy_version":policy.version,"policy_revision":revision,"active_demands":totals.get::<i64,_>("active"),"demand_history":totals.get::<i64,_>("history"),"reserved_demand_bytes":totals.get::<i64,_>("reserved"),"reserved_background_bytes":policy.max_job_bytes*u64::from(policy.background_job_slots),"pins":pins,"interest_known":value.as_ref().is_some_and(|v|v.confirmed_position.is_some()),"interest_stale":value.as_ref().map(|v|stale(v,&policy)),"interest_revision":interest_revision,"interest_source_generation":value.as_ref().map(|v|&v.source_generation),"interest_source_revision":value.as_ref().map(|v|v.source_revision),"eviction_enabled":policy.allow_eviction,"privacy":"operator status excludes private centers and raw event payloads"});
    tx.commit().await?;
    Ok(result)
}
