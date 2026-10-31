//! Durable admission, reconciliation and demand history.
use super::*;
pub(super) async fn withdraw_demand_interests(db: &mut PgConnection, ids: &[String]) -> Result<()> {
    sqlx::query("SELECT edda_cache.withdraw_demand_interests($1)")
        .bind(ids)
        .execute(db)
        .await?;
    Ok(())
}
pub(super) async fn expire(db: &mut PgConnection) -> Result<u64> {
    let ids:Vec<String>=sqlx::query_scalar("UPDATE edda_cache.demand SET state='expired' WHERE id IN (SELECT id FROM edda_cache.demand WHERE state='active' AND expires_at<=clock_timestamp() ORDER BY expires_at LIMIT 256) RETURNING id").fetch_all(&mut *db).await?;
    withdraw_demand_interests(db, &ids).await?;
    Ok(ids.len() as u64)
}
pub(super) fn request_hash(request: &DemandRequest) -> Result<String> {
    Ok(digest(&serde_json::to_vec(
        &json!({"center":request.center,"radius_ly":request.radius_ly,"tier":request.tier,"query_fingerprint":request.query_fingerprint}),
    )?))
}
pub(super) fn receipt(row: &sqlx::postgres::PgRow, status: &str, reason: &str) -> DemandReceipt {
    DemandReceipt {
        status: status.into(),
        demand_id: Some(row.get("id")),
        expires_at: Some(row.get("expiry")),
        reason: reason.into(),
        phase: Some(row.get("phase")),
        admitted_systems: row.get::<i32, _>("system_count") as u32,
    }
}
pub(super) async fn demand_row(db: &mut PgConnection, id: &str) -> Result<sqlx::postgres::PgRow> {
    Ok(sqlx::query("SELECT *,expires_at::text AS expiry,cardinality(systems) AS system_count FROM edda_cache.demand WHERE id=$1").bind(id).fetch_one(db).await?)
}
pub(super) async fn bind_key(
    db: &mut PgConnection,
    scope: &AuthScope,
    key: &str,
    hash: &str,
    id: &str,
) -> Result<()> {
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_cache.demand_key")
        .fetch_one(&mut *db)
        .await?;
    let aliases: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_cache.demand_key WHERE demand_id=$1")
            .bind(id)
            .fetch_one(&mut *db)
            .await?;
    ensure!(
        count < 32768 && aliases < 128,
        "demand idempotency history capacity reached"
    );
    sqlx::query("INSERT INTO edda_cache.demand_key VALUES($1,$2,$3,$4)")
        .bind(scope.principal())
        .bind(key)
        .bind(hash)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}
pub async fn admit(
    db: &mut PgConnection,
    scope: &AuthScope,
    request: &DemandRequest,
) -> Result<DemandReceipt> {
    request.validate()?;
    edda_pg_session::ensure_typed_or_idle_connection(db).await?;
    let mut tx = db.begin().await?;
    lock(&mut tx).await?;
    let (policy, revision) = read_policy(&mut tx).await?;
    ensure!(
        scope.commander() == &policy.commander_id,
        "authenticated scope is not configured commander"
    );
    if request.radius_ly > policy.max_radius_ly {
        tx.commit().await?;
        return Ok(DemandReceipt::rejected("rejected_budget", "radius_cap"));
    }
    expire(&mut tx).await?;
    let requests: i32 = sqlx::query_scalar("SELECT edda_cache.consume_rate($1)")
        .bind(scope.principal())
        .fetch_one(&mut *tx)
        .await?;
    if requests > policy.requests_per_minute as i32 {
        tx.commit().await?;
        return Ok(DemandReceipt::rejected(
            "rate_limited",
            "principal_rate_cap",
        ));
    }
    let key = digest(request.idempotency_key.as_bytes());
    let hash = request_hash(request)?;
    let prior=sqlx::query("SELECT d.*,d.expires_at::text AS expiry,cardinality(d.systems) AS system_count,k.request_hash AS key_hash FROM edda_cache.demand_key k JOIN edda_cache.demand d ON d.id=k.demand_id WHERE k.principal_id=$1 AND k.idempotency_hash=$2").bind(scope.principal()).bind(&key).fetch_optional(&mut *tx).await?;
    if let Some(row) = prior {
        if row.get::<String, _>("key_hash") != hash {
            tx.commit().await?;
            return Ok(DemandReceipt::rejected(
                "rejected_budget",
                "idempotency_conflict",
            ));
        }
        let value = receipt(
            &row,
            "coalesced",
            if row.get::<String, _>("state") == "active" {
                "existing_intent"
            } else {
                "intent_expired"
            },
        );
        tx.commit().await?;
        return Ok(value);
    }
    let scopes=sqlx::query("SELECT *,expires_at::text AS expiry,cardinality(systems) AS system_count FROM edda_cache.demand WHERE principal_id=$1 AND state='active' AND expires_at>clock_timestamp() ORDER BY created_at LIMIT 65").bind(scope.principal()).fetch_all(&mut *tx).await?;
    for row in &scopes {
        let existing: DemandRequest = serde_json::from_value(row.get("request"))?;
        if existing.tier == request.tier
            && existing.center.distance_ly(request.center) + request.radius_ly <= existing.radius_ly
        {
            let id: String = row.get("id");
            bind_key(&mut tx, scope, &key, &hash, &id).await?;
            let value = receipt(row, "coalesced", "contained_scope");
            tx.commit().await?;
            return Ok(value);
        }
    }
    if scopes.len() >= policy.max_active_per_principal as usize {
        tx.commit().await?;
        return Ok(DemandReceipt::rejected(
            "rejected_budget",
            "principal_scope_cap",
        ));
    }
    let cooldown:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_cache.demand WHERE principal_id=$1 AND request_hash=$2 AND state='expired' AND expires_at>clock_timestamp()-($3::double precision*interval '1 second'))").bind(scope.principal()).bind(&hash).bind(f64::from(policy.cooldown_seconds)).fetch_one(&mut *tx).await?;
    if cooldown {
        tx.commit().await?;
        return Ok(DemandReceipt::rejected("rate_limited", "scope_cooldown"));
    }
    let (systems, truncated) = cache_data::systems_within(
        &mut tx,
        request.center,
        request.radius_ly,
        request.tier,
        policy.minimum_normalizer_revision,
        policy.max_scope_systems,
    )
    .await?;
    if truncated {
        tx.commit().await?;
        return Ok(DemandReceipt::rejected("rejected_budget", "system_cap"));
    }
    let reserved = policy.max_job_bytes
        * if systems.is_empty() {
            u64::from(policy.max_scope_systems)
        } else {
            systems.len() as u64
        };
    let totals=sqlx::query("SELECT count(*) AS count,coalesce(sum(reserved_bytes),0)::bigint AS bytes FROM edda_cache.demand WHERE state='active' AND expires_at>clock_timestamp()").fetch_one(&mut *tx).await?;
    let background = policy.max_job_bytes * u64::from(policy.background_job_slots);
    if totals.get::<i64, _>("count") >= i64::from(policy.max_active_global)
        || totals.get::<i64, _>("bytes") as u64 + reserved + background > policy.max_reserved_bytes
    {
        tx.commit().await?;
        return Ok(DemandReceipt::rejected(
            "rejected_budget",
            "global_work_budget",
        ));
    }
    let history: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_cache.demand")
        .fetch_one(&mut *tx)
        .await?;
    if history >= 8192 {
        tx.commit().await?;
        return Ok(DemandReceipt::rejected(
            "rejected_budget",
            "demand_history_capacity",
        ));
    }
    let resources = crate::resources::gate(&mut tx, reserved).await?;
    if !crate::resources::allowed(&resources)? {
        let reason = crate::resources::reason(&resources)?.to_owned();
        tx.commit().await?;
        return Ok(DemandReceipt::rejected("rejected_budget", &reason));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let generation = edda_catalog::catalog_generation(&mut tx).await?;
    let addresses = systems
        .iter()
        .map(|s| s.address.to_string())
        .collect::<Vec<_>>();
    sqlx::query("INSERT INTO edda_cache.demand(id,principal_id,request,request_hash,policy_revision,required_generation,frozen_policy,systems,reserved_bytes,expires_at,state,phase) VALUES($1,$2,$3,$4,$5,$6,$7,($8::text[])::numeric[],$9,clock_timestamp()+($10::double precision*interval '1 second'),'active',$11)")
        .bind(&id).bind(scope.principal()).bind(serde_json::to_value(request)?).bind(&hash).bind(revision).bind(generation).bind(serde_json::to_value(&policy)?).bind(addresses).bind(reserved as i64).bind(f64::from(policy.demand_ttl_seconds)).bind(if systems.is_empty(){"waiting_for_source"}else{"queued"}).execute(&mut *tx).await?;
    bind_key(&mut tx, scope, &key, &hash, &id).await?;
    reconcile_demand(&mut tx, &id).await?;
    let value = receipt(
        &demand_row(&mut tx, &id).await?,
        "accepted",
        "bounded_intent_admitted",
    );
    tx.commit().await?;
    Ok(value)
}
pub(super) async fn reconcile_demand(db: &mut PgConnection, id: &str) -> Result<()> {
    let row = demand_row(db, id).await?;
    let policy: Policy = serde_json::from_value(row.get("frozen_policy"))?;
    let request: DemandRequest = serde_json::from_value(row.get("request"))?;
    let mut addresses: Vec<String> =
        sqlx::query_scalar("SELECT systems::text[] FROM edda_cache.demand WHERE id=$1")
            .bind(id)
            .fetch_one(&mut *db)
            .await?;
    if addresses.is_empty() {
        let (systems, truncated) = cache_data::systems_within(
            db,
            request.center,
            request.radius_ly,
            request.tier,
            policy.minimum_normalizer_revision,
            policy.max_scope_systems,
        )
        .await?;
        if truncated {
            sqlx::query("UPDATE edda_cache.demand SET phase='budget_deferred',checked_at=clock_timestamp() WHERE id=$1").bind(id).execute(db).await?;
            return Ok(());
        }
        addresses = systems.iter().map(|s| s.address.to_string()).collect();
        sqlx::query("UPDATE edda_cache.demand SET systems=($2::text[])::numeric[] WHERE id=$1")
            .bind(id)
            .bind(&addresses)
            .execute(&mut *db)
            .await?;
    }
    let mut resource_deferred = false;
    for address in &addresses {
        let result: Value = sqlx::query_scalar(
            "SELECT edda_cache.queue_demand_work(($1::text)::uuid,($2::text)::numeric)",
        )
        .bind(id)
        .bind(address)
        .fetch_one(&mut *db)
        .await?;
        resource_deferred |= result["status"] == "resource_deferred";
    }
    let jobs: Vec<String> = sqlx::query_scalar(
        "SELECT job_id FROM edda_cache.demand_work WHERE demand_id=$1 ORDER BY job_id",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    let states = edda_ingestion::work_states(db, &jobs).await?;
    let phase = if resource_deferred {
        "budget_deferred"
    } else if states.is_empty() {
        "waiting_for_source"
    } else if states.iter().all(|(_, s)| s == "complete") {
        "processed"
    } else if states
        .iter()
        .any(|(_, s)| matches!(s.as_str(), "queued" | "leased" | "retry_wait"))
    {
        "queued"
    } else {
        "waiting_for_source"
    };
    sqlx::query("UPDATE edda_cache.demand SET phase=$2,checked_at=clock_timestamp() WHERE id=$1")
        .bind(id)
        .bind(phase)
        .execute(db)
        .await?;
    Ok(())
}
pub async fn prune_demands(
    db: &mut PgConnection,
    older_than_seconds: u32,
    limit: u32,
    dry_run: bool,
) -> Result<Value> {
    ensure!(
        (3600..=30 * 86400).contains(&older_than_seconds) && (1..=256).contains(&limit),
        "invalid finite demand-history prune bounds"
    );
    edda_pg_session::ensure_typed_or_idle_connection(db).await?;
    let mut tx = db.begin().await?;
    if dry_run {
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *tx)
            .await?;
    } else {
        lock(&mut tx).await?;
    }
    let ids:Vec<String>=sqlx::query_scalar("SELECT id FROM edda_cache.demand WHERE state='expired' AND expires_at<clock_timestamp()-($1::double precision*interval '1 second') ORDER BY expires_at,id LIMIT $2").bind(f64::from(older_than_seconds)).bind(i64::from(limit)).fetch_all(&mut *tx).await?;
    if !dry_run {
        withdraw_demand_interests(&mut tx, &ids).await?;
        sqlx::query("DELETE FROM edda_cache.demand_key WHERE demand_id=ANY($1)")
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM edda_cache.demand_work WHERE demand_id=ANY($1)")
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM edda_cache.demand WHERE id=ANY($1)")
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(
        json!({"dry_run":dry_run,"candidate_demand_ids":ids,"removed":if dry_run{0}else{ids.len()},"minimum_age_seconds":older_than_seconds,"limit":limit,"job_and_catalog_history_preserved":true}),
    )
}
