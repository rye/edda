#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
#[path = "support/mod.rs"]
mod support;
use anyhow::{Result, ensure};
use edda_cache::{AuthScope, admit, configure, plan_watermark, tick, update_interest};
use edda_catalog::{
    read::{SystemSelector, read_body},
    retention::EvictionTier,
};
use edda_domain::{CoarseInterest, CommanderId, GameBodyId, PositionLy, SystemAddress, SystemId};
use edda_test_support::TestDatabase;
use serde_json::json;
use sqlx::PgConnection;

fn scope() -> AuthScope {
    AuthScope::authenticated("resource-test", CommanderId::new("synthetic").unwrap()).unwrap()
}
async fn public_fixture(db: &mut PgConnection) -> Result<()> {
    let make = |id: u64, x: f64| json!({"system_address":id.to_string(),"name":format!("Public {id}"),"provider":"edsm","position_ly":{"x":x,"y":0,"z":0},"bodies":[common::body(1,&format!("Public {id} 1"),json!([]),json!({"polonium":1}))],"observed_at":"2026-01-01T00:00:00Z"});
    let fixture =
        common::Extract::from_systems(&[make(42, 0.0), make(43, 1000.0)], "resource-cache-public")?;
    edda_catalog::load_extract(db, &fixture.0).await?;
    Ok(())
}
async fn identities(db: &mut PgConnection) -> Result<Vec<SystemId>> {
    let ids: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM edda_catalog.system_catalog ORDER BY system_address")
            .fetch_all(db)
            .await?;
    ids.into_iter().map(SystemId::new).collect()
}
async fn raw_demand(db: &mut PgConnection, policy: &edda_cache::Policy) -> sqlx::Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO edda_cache.demand(id,principal_id,request,request_hash,policy_revision,required_generation,frozen_policy,systems,reserved_bytes,expires_at,state,phase) VALUES($1,'raw-resource-test',$2,$3,1,1,$4,ARRAY[42]::numeric[],$5,clock_timestamp()+interval '60 seconds','active','queued')")
        .bind(&id).bind(serde_json::to_value(support::request(0.0,0.0,"raw-resource-test-0001")).unwrap())
        .bind("c".repeat(64)).bind(serde_json::to_value(policy).unwrap()).bind(policy.max_job_bytes as i64).execute(db).await?;
    Ok(id)
}

#[tokio::test]
#[ignore = "explicit disposable cache resource admission, SQL-boundary and retained-read proof"]
async fn resources_fail_closed_without_disabling_retained_reads_or_expiry() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_cache::migrate(&mut db).await?;
    let mut p = support::policy();
    p.background_job_slots = 1;
    p.max_reserved_bytes = 4 * 1048576;
    configure(&mut db, &p, None).await?;
    public_fixture(&mut db).await?;
    let denied = admit(
        &mut db,
        &scope(),
        &support::request(0.0, 0.0, "unconfigured-resource-01"),
    )
    .await?;
    ensure!(denied.status == "rejected_budget" && denied.reason == "resource_policy_unconfigured");
    let error = raw_demand(&mut db, &p).await.unwrap_err();
    ensure!(
        error
            .to_string()
            .contains("cache resource admission refused"),
        "direct SQL lacked resource gate: {error}"
    );
    let fixture = resources::ResourceFixture::install(&mut db).await?;
    let direct = raw_demand(&mut db, &p).await?; // valid control under the same SQL privileges
    update_interest(
        &mut db,
        &CoarseInterest {
            schema_version: 1,
            commander_id: CommanderId::new("synthetic")?,
            source_generation: "e".repeat(64),
            source_revision: 1,
            confirmed_position: Some(PositionLy {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            }),
            observed_at: Some("2026-01-01T00:00:00Z".into()),
            received_at_unix: None,
            transport_gap: false,
        },
    )
    .await?;
    let accepted = admit(
        &mut db,
        &scope(),
        &support::request(0.0, 0.0, "accepted-resource-0001"),
    )
    .await?;
    ensure!(accepted.status == "accepted");
    let mut pressure = fixture.policy.clone();
    pressure.max_staging_bytes = 1;
    std::fs::write(
        pressure.staging_root.join("bounded-pressure-fixture"),
        [0, 1],
    )?;
    edda_ingestion::configure_resource_policy(&mut db, &pressure).await?;
    let observed = edda_ingestion::observe_resources(&mut db).await?;
    ensure!(
        observed["allowed"] == false && observed["pressure_latched"] == true,
        "measured staging pressure was not durably latched: {observed}"
    );
    let denied = admit(
        &mut db,
        &scope(),
        &support::request(1000.0, 0.0, "pressure-resource-0001"),
    )
    .await?;
    ensure!(denied.status == "rejected_budget" && denied.reason == "resource_pressure_latched");
    ensure!(
        raw_demand(&mut db, &p)
            .await
            .unwrap_err()
            .to_string()
            .contains("cache resource admission refused")
    );
    let direct_queue: serde_json::Value =
        sqlx::query_scalar("SELECT edda_cache.queue_demand_work(($1::text)::uuid,42)")
            .bind(direct)
            .fetch_one(&mut db)
            .await?;
    ensure!(
        direct_queue["status"] == "resource_deferred",
        "direct queue port bypassed pressure: {direct_queue}"
    );
    let direct_background: serde_json::Value =
        sqlx::query_scalar("SELECT edda_cache.set_background_work(ARRAY[42]::numeric[])")
            .fetch_one(&mut db)
            .await?;
    ensure!(
        direct_background["status"] == "resource_deferred" && direct_background["count"] == 0,
        "direct background port bypassed pressure: {direct_background}"
    );
    let latch: bool =
        sqlx::query_scalar("SELECT pressure_latched FROM edda_ingestion.resource_observation")
            .fetch_one(&mut db)
            .await?;
    ensure!(
        latch,
        "rejected admission rolled back committed pressure evidence"
    );
    let body = read_body(
        &mut db,
        &SystemSelector::Address {
            system_address: SystemAddress::new(42),
        },
        GameBodyId(1),
    )
    .await?;
    ensure!(
        body["body"]["materials"][0]["percent"].as_f64() == Some(1.0),
        "resource pressure disabled retained reads"
    );
    sqlx::query(
        "UPDATE edda_cache.demand SET expires_at=clock_timestamp()-interval '1 second' WHERE id=$1",
    )
    .bind(accepted.demand_id)
    .execute(&mut db)
    .await?;
    let tick = tick(&mut db).await?;
    ensure!(
        tick["status"] == "resource_deferred"
            && tick["expired_demands"] == 1
            && tick["background_jobs"] == 0,
        "pressure prevented expiry/backpressure: {tick}"
    );
    let identities: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
        .fetch_one(&mut db)
        .await?;
    ensure!(
        identities == 2,
        "resource rejection removed permanent identities"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable frozen reservation growth-factor and guarded watermark dry-run proof"]
async fn frozen_commitments_gate_sql_and_watermark_plans_remain_bounded_and_guarded() -> Result<()>
{
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_cache::migrate(&mut db).await?;
    let p = support::policy();
    configure(&mut db, &p, None).await?;
    public_fixture(&mut db).await?;
    let fixture = resources::ResourceFixture::install(&mut db).await?;
    let bytes: i64 =
        sqlx::query_scalar("SELECT pg_catalog.pg_database_size(pg_catalog.current_database())")
            .fetch_one(&mut db)
            .await?;
    let mut tight = fixture.policy.clone();
    tight.max_database_bytes = ((bytes as u64 + 512 * 1024) * 100) / 90;
    tight.database_growth_factor = 128;
    edda_ingestion::configure_resource_policy(&mut db, &tight).await?;
    ensure!(
        edda_ingestion::observe_resources(&mut db).await?["allowed"] == true,
        "control live database was already high"
    );
    ensure!(edda_ingestion::resource_admission(&mut db, 0, 0, 0).await?["allowed"] == true);
    let denied = admit(
        &mut db,
        &scope(),
        &support::request(0.0, 0.0, "future-growth-resource-01"),
    )
    .await?;
    ensure!(
        denied.reason == "resource_database_high",
        "frozen growth factor was ignored: {denied:?}"
    );
    ensure!(
        raw_demand(&mut db, &p)
            .await
            .unwrap_err()
            .to_string()
            .contains("resource_database_high"),
        "direct SQL did not derive the same frozen requirement"
    );
    update_interest(
        &mut db,
        &CoarseInterest {
            schema_version: 1,
            commander_id: CommanderId::new("synthetic")?,
            source_generation: "e".repeat(64),
            source_revision: 1,
            confirmed_position: Some(PositionLy {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            }),
            observed_at: Some("2026-01-01T00:00:00Z".into()),
            received_at_unix: None,
            transport_gap: false,
        },
    )
    .await?;
    let mut high = fixture.policy.clone();
    high.max_database_bytes = 1048576;
    edda_ingestion::configure_resource_policy(&mut db, &high).await?;
    let observation = edda_ingestion::observe_resources(&mut db).await?;
    ensure!(observation["pressure_latched"] == true);
    let ids = identities(&mut db).await?;
    let generation = edda_catalog::catalog_generation(&mut db).await?;
    let before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_catalog.body_material_observation")
            .fetch_one(&mut db)
            .await?;
    let plan = plan_watermark(&mut db, &ids, EvictionTier::BodyMaterials, 100).await?;
    ensure!(
        plan["status"] == "planned"
            && plan["automatic_execution"] == false
            && plan["physical_reclaim_bytes"].is_null()
    );
    ensure!(
        plan["target_to_low_bytes"].as_u64().unwrap() > 0
            && plan["plan"]["protected_system_ids"] == json!([ids[0].get()])
            && plan["plan"]["system_ids"] == json!([ids[1].get()]),
        "dry-run lost guards or physical target: {plan}"
    );
    ensure!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_catalog.body_material_observation")
            .fetch_one(&mut db)
            .await?
            == before
            && edda_catalog::catalog_generation(&mut db).await? == generation,
        "watermark planning deleted retained data"
    );
    ensure!(
        plan_watermark(&mut db, &[], EvictionTier::BodyMaterials, 100)
            .await
            .is_err()
    );
    ensure!(
        plan_watermark(&mut db, &ids, EvictionTier::BodyMaterials, 250001)
            .await
            .is_err()
    );
    edda_ingestion::configure_resource_policy(&mut db, &fixture.policy).await?;
    ensure!(edda_ingestion::observe_resources(&mut db).await?["pressure_latched"] == false);
    ensure!(
        plan_watermark(&mut db, &ids, EvictionTier::BodyMaterials, 100).await?["status"]
            == "no_database_reclaim_target"
    );
    Ok(())
}
