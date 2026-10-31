//! SQL callers cannot bypass the bounded demand DTO through JSON null/history.
#[allow(dead_code)]
#[path = "../../edda-cache/tests/support/mod.rs"]
mod fixture;
use anyhow::{Result, ensure};
use edda_runtime::{RoleSet, authorize_login, configure_roles, verify_cache_service};
use edda_test_support::TestDatabase;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

async fn permits_insert(
    cache: &mut PgConnection,
    request: &Value,
    frozen_policy: &Value,
    state: &str,
    id: &str,
    principal: &str,
) -> Result<bool> {
    let mut tx = cache.begin().await?;
    let accepted = sqlx::query("INSERT INTO edda_cache.demand(id,principal_id,request,request_hash,policy_revision,required_generation,frozen_policy,systems,reserved_bytes,expires_at,state,phase) VALUES($1,$2,$3,$4,1,0,$5,'{}'::numeric[],2097152,clock_timestamp()+interval '30 seconds',$6,'waiting_for_source')")
        .bind(id).bind(principal).bind(request).bind("a".repeat(64)).bind(frozen_policy).bind(state).execute(&mut *tx).await.is_ok();
    tx.rollback().await?;
    Ok(accepted)
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL actual-login demand JSON/storage boundary proof"]
async fn restricted_demand_insert_requires_typed_bounded_active_intent() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = RoleSet::with_prefix(database.name());
    let login = format!("{}_login", database.name());
    let mut cleanup = roles.names();
    cleanup.push(login.clone());
    database.register_role_cleanup(cleanup)?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let _resources = resources::ResourceFixture::install(&mut admin).await?;
    let mut policy = fixture::policy();
    policy.max_reserved_bytes = 64 * 1024 * 1024;
    edda_cache::configure(&mut admin, &policy, None).await?;
    configure_roles(&mut admin, &roles).await?;
    authorize_login(&mut admin, &login, "cache").await?;
    let mut cache = PgConnection::connect_with(&database.options().username(&login)).await?;
    verify_cache_service(&mut cache).await?;
    let request = serde_json::to_value(fixture::request(0.0, 0.0, "typed-demand-key-0001"))?;
    let frozen = serde_json::to_value(&policy)?;
    let id = uuid::Uuid::new_v4().to_string();
    // A valid direct INSERT really is permitted, so denial tests are not merely
    // observing missing SQL privileges or unrelated capacity exhaustion.
    ensure!(permits_insert(&mut cache, &request, &frozen, "active", &id, "mcp").await?);
    ensure!(
        !permits_insert(&mut cache, &request, &frozen, "expired", &id, "mcp").await?,
        "new expired intent bypassed admission"
    );
    for field in [
        "tier",
        "query_fingerprint",
        "idempotency_key",
        "center",
        "radius_ly",
    ] {
        let mut null = request.clone();
        null[field] = Value::Null;
        ensure!(
            !permits_insert(&mut cache, &null, &frozen, "active", &id, "mcp").await?,
            "JSON null {field} bypassed validation"
        );
        let mut absent = request.clone();
        absent.as_object_mut().unwrap().remove(field);
        ensure!(
            !permits_insert(&mut cache, &absent, &frozen, "active", &id, "mcp").await?,
            "missing {field} bypassed validation"
        );
    }
    for coordinate in ["x", "y", "z"] {
        let mut null = request.clone();
        null["center"][coordinate] = Value::Null;
        ensure!(
            !permits_insert(&mut cache, &null, &frozen, "active", &id, "mcp").await?,
            "null coordinate bypassed validation"
        );
        let mut absent = request.clone();
        absent["center"].as_object_mut().unwrap().remove(coordinate);
        ensure!(
            !permits_insert(&mut cache, &absent, &frozen, "active", &id, "mcp").await?,
            "missing coordinate bypassed validation"
        );
    }
    let mut string_radius = request.clone();
    string_radius["radius_ly"] = json!("0");
    ensure!(!permits_insert(&mut cache, &string_radius, &frozen, "active", &id, "mcp").await?);
    let mut oversized = request.clone();
    oversized["private_payload"] = json!("x".repeat(20000));
    let mut oversized_policy = frozen.clone();
    oversized_policy["private_payload"] = json!("x".repeat(20000));
    for state in ["active", "expired"] {
        ensure!(
            !permits_insert(&mut cache, &oversized, &frozen, state, &id, "mcp").await?,
            "oversized request persisted"
        );
        ensure!(
            !permits_insert(&mut cache, &request, &oversized_policy, state, &id, "mcp").await?,
            "oversized frozen JSON persisted"
        );
        ensure!(
            !permits_insert(
                &mut cache,
                &request,
                &frozen,
                state,
                &"a".repeat(20000),
                "mcp"
            )
            .await?,
            "unbounded demand ID persisted"
        );
        ensure!(
            !permits_insert(
                &mut cache,
                &request,
                &frozen,
                state,
                &id,
                &"a".repeat(20000)
            )
            .await?,
            "unbounded principal persisted"
        );
    }
    let scope = edda_cache::AuthScope::authenticated("mcp", policy.commander_id.clone())?;
    let receipt = edda_cache::admit(
        &mut cache,
        &scope,
        &fixture::request(0.0, 0.0, "normal-positive-key-0001"),
    )
    .await?;
    ensure!(
        receipt.status == "accepted",
        "ordinary positive admission regressed"
    );
    // Preserve explicit expiration/history maintenance, including after policy
    // replacement when an old frozen policy must no longer be interpreted.
    let demand_id = receipt.demand_id.unwrap();
    sqlx::query("UPDATE edda_cache.demand SET state='expired' WHERE id=$1")
        .bind(&demand_id)
        .execute(&mut cache)
        .await?;
    sqlx::query(
        "UPDATE edda_cache.demand SET expires_at=clock_timestamp()-interval '2 hours' WHERE id=$1",
    )
    .bind(&demand_id)
    .execute(&mut admin)
    .await?;
    edda_cache::configure(&mut admin, &policy, Some(1)).await?;
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_cache.demand")
        .fetch_one(&mut cache)
        .await?;
    ensure!(remaining == 1, "denied INSERTs left partial history");
    Ok(())
}
