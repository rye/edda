#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "support/mod.rs"]
mod policy;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Result, ensure};
use common::{Extract, body};
use edda_cache::{
    AuthScope, admit, configure, refresh_protection, set_pin, status, tick, update_interest,
};
use edda_domain::{CoarseInterest, CommanderId, PositionLy, SystemId};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::Connection;

fn system(id: u64, x: f64, y: f64, bodies: Value) -> Value {
    json!({"system_address":id.to_string(),"name":format!("Synthetic {id}"),"position_ly":{"x":x,"y":y,"z":0},"bodies":bodies,"observed_at":"2026-01-01T00:00:00Z","provider":"edsm"})
}
fn interest(x: f64, revision: u64) -> CoarseInterest {
    CoarseInterest {
        schema_version: 1,
        commander_id: CommanderId::new("synthetic").unwrap(),
        source_generation: "b".repeat(64),
        source_revision: revision,
        confirmed_position: Some(PositionLy { x, y: 0.0, z: 0.0 }),
        observed_at: Some("2000-01-01T00:00:00Z".into()),
        received_at_unix: Some(1792950000),
        transport_gap: false,
    }
}
fn scope(principal: &str) -> AuthScope {
    AuthScope::authenticated(principal, CommanderId::new("synthetic").unwrap()).unwrap()
}
async fn count(db: &mut sqlx::PgConnection, sql: &str) -> Result<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(db).await?)
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL demand admission, expiry and bounded-source proof"]
async fn admission_coalescing_rate_scope_bytes_and_expiry_are_durable() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_cache::migrate(&mut db).await?;
    edda_cache::migrate(&mut db).await?;
    let _resources = resources::ResourceFixture::install(&mut db).await?;
    ensure!(status(&mut db).await?["status"] == "unconfigured");
    let p = policy::policy();
    configure(&mut db, &p, None).await?;
    let fixture = Extract::from_systems(
        &[
            system(42, 0.0, 0.0, Value::Null),
            system(43, 3.0, 0.0, Value::Null),
            system(44, 100.0, 0.0, Value::Null),
        ],
        "public-coordinates",
    )?;
    edda_catalog::load_extract(&mut db, &fixture.0).await?;
    ensure!(
        refresh_protection(&mut db).await.is_err(),
        "missing interest certified complete eviction protection"
    );
    let before = count(&mut db, "SELECT count(*) FROM edda_catalog.system_catalog").await?;
    update_interest(&mut db, &interest(1000.0, 1)).await?;
    ensure!(
        count(&mut db, "SELECT count(*) FROM edda_catalog.system_catalog").await? == before,
        "private position became public identity"
    );
    let auth = scope("mcp");
    let r = policy::request(0.0, 10.0, "synthetic-key-0001");
    let first = admit(&mut db, &auth, &r).await?;
    ensure!(
        first.status == "accepted"
            && first.admitted_systems == 2
            && first.phase.as_deref() == Some("waiting_for_source")
    );
    ensure!(admit(&mut db, &auth, &r).await?.demand_id == first.demand_id);
    let contained = admit(
        &mut db,
        &auth,
        &policy::request(1.0, 1.0, "synthetic-key-0002"),
    )
    .await?;
    ensure!(contained.status == "coalesced" && contained.demand_id == first.demand_id);
    let conflict = admit(
        &mut db,
        &auth,
        &policy::request(100.0, 0.0, "synthetic-key-0001"),
    )
    .await?;
    ensure!(conflict.reason == "idempotency_conflict");
    ensure!(
        admit(&mut db, &auth, &r).await?.status == "rate_limited",
        "idempotent retries bypassed per-principal rate cap"
    );
    ensure!(count(&mut db,"SELECT count(*) FROM edda_ingestion.work WHERE state='waiting_for_source' AND attempts=0").await?==2);
    sqlx::query("UPDATE edda_cache.principal_rate SET window_started=clock_timestamp()-interval '2 minutes'").execute(&mut db).await?;
    let next = admit(
        &mut db,
        &auth,
        &policy::request(100.0, 0.0, "synthetic-key-0003"),
    )
    .await?;
    ensure!(next.status == "accepted");
    let rejected = admit(
        &mut db,
        &auth,
        &policy::request(500.0, 0.0, "synthetic-key-0004"),
    )
    .await?;
    ensure!(rejected.reason == "global_work_budget");
    let mut other = p.clone();
    other.commander_id = CommanderId::new("other").unwrap();
    ensure!(configure(&mut db, &other, Some(1)).await.is_err());
    let wrong = AuthScope::authenticated("other", CommanderId::new("other").unwrap())?;
    ensure!(admit(&mut db, &wrong, &r).await.is_err());
    sqlx::query(
        "UPDATE edda_cache.demand SET expires_at=clock_timestamp()-interval '1 second' WHERE id=$1",
    )
    .bind(first.demand_id.as_deref())
    .execute(&mut db)
    .await?;
    let result = tick(&mut db).await?;
    ensure!(result["expired_demands"] == 1 && status(&mut db).await?["interest_stale"] == true);
    ensure!(count(&mut db,"SELECT count(*) FROM edda_ingestion.work WHERE last_error='interest_expired' AND priority=0").await?==2,"expired demand kept queue priority/work alive");
    let cooldown = admit(
        &mut db,
        &auth,
        &policy::request(0.0, 10.0, "synthetic-key-0005"),
    )
    .await?;
    ensure!(cooldown.reason == "scope_cooldown");
    let generation = edda_catalog::catalog_generation(&mut db).await?;
    ensure!(
        generation == 1,
        "admission launched public merges or source preparation"
    );
    sqlx::query("UPDATE edda_cache.demand SET expires_at=clock_timestamp()-interval '2 hours' WHERE state='expired'").execute(&mut db).await?;
    let dry = edda_cache::prune_demands(&mut db, 3600, 100, true).await?;
    ensure!(dry["removed"] == 0 && dry["candidate_demand_ids"].as_array().unwrap().len() == 1);
    let history = count(&mut db, "SELECT count(*) FROM edda_ingestion.work").await?;
    ensure!(edda_cache::prune_demands(&mut db, 3600, 100, false).await?["removed"] == 1);
    ensure!(
        count(&mut db, "SELECT count(*) FROM edda_ingestion.work").await? == history
            && status(&mut db).await?["active_demands"] == 1,
        "demand cleanup removed job history or active intent"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL stale-plan, geographic guard and interest atomicity proof"]
async fn confirmed_interest_pins_and_leases_protect_detail_atomically() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_cache::migrate(&mut db).await?;
    let _resources = resources::ResourceFixture::install(&mut db).await?;
    let mut p = policy::policy();
    p.allow_eviction = true;
    configure(&mut db, &p, None).await?;
    let material = json!([body(1, "Synthetic 1", json!([]), json!({"polonium":1}))]);
    let fixture = Extract::from_systems(
        &[
            system(42, 0.0, 0.0, material.clone()),
            system(43, 150.0, 0.0, material.clone()),
            system(44, 150.001, 0.0, material.clone()),
            system(45, 100.0, 120.0, material),
        ],
        "guard-source",
    )?;
    edda_catalog::load_extract(&mut db, &fixture.0).await?;
    update_interest(&mut db, &interest(0.0, 1)).await?;
    let protection = refresh_protection(&mut db).await?;
    ensure!(
        protection["commander_protected_systems"] == 2,
        "guard radius used a cube or excluded exact boundary"
    );
    let ids: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM edda_catalog.system_catalog ORDER BY system_address")
            .fetch_all(&mut db)
            .await?;
    let outside = SystemId::new(ids[2])?;
    let plan = edda_cache::plan_eviction(
        &mut db,
        &[SystemId::new(ids[0])?, outside],
        edda_catalog::retention::EvictionTier::BodyMaterials,
        1000,
    )
    .await?;
    ensure!(plan["protected_system_ids"][0] == ids[0] && plan["system_ids"][0] == ids[2]);
    let guard_revision = edda_catalog::retention::protection_revision(&mut db).await?;
    {
        let mut tx = db.begin().await?;
        update_interest(&mut tx, &interest(1000.0, 2)).await?;
        tx.rollback().await?;
    }
    ensure!(
        edda_catalog::retention::protection_revision(&mut db).await? == guard_revision,
        "rolled-back interest invalidated committed guards"
    );
    set_pin(&mut db, outside, true).await?;
    ensure!(
        edda_cache::execute_eviction(
            &mut db,
            plan["plan_id"].as_str().unwrap(),
            plan["catalog_generation"].as_i64().unwrap()
        )
        .await
        .is_err(),
        "old plan evicted newly pinned data"
    );
    let projection = refresh_protection(&mut db).await?;
    ensure!(projection["pinned_systems"] == 1 && projection["guarded_systems"] == 3);
    let source = edda_ingestion::PreparedSource::inspect(&fixture.0)?;
    edda_ingestion::register_prepared_source(&mut db, &source).await?;
    let request = edda_ingestion::Request {
        systems: [edda_domain::SystemAddress::new(45)].into_iter().collect(),
        tier: edda_ingestion::DetailTier::BodyMaterials,
        priority: 50,
        reasons: ["operator".into()].into_iter().collect(),
        policy_version: p.version.clone(),
        required_generation: 0,
        required_revision: 2,
        required_observed_after: None,
        retry_seconds: 3600,
        max_attempts: 2,
        max_bytes: 1048576,
        max_bodies: 100,
    };
    edda_ingestion::enqueue(&mut db, &request).await?;
    let lease = edda_ingestion::claim(&mut db, "synthetic-worker", 60)
        .await?
        .unwrap();
    ensure!(refresh_protection(&mut db).await?["active_lease_systems"] == 1);
    let leased = edda_cache::plan_eviction(
        &mut db,
        &[SystemId::new(ids[3])?],
        edda_catalog::retention::EvictionTier::BodyMaterials,
        1000,
    )
    .await?;
    ensure!(
        leased["system_ids"].as_array().unwrap().is_empty(),
        "active lease was not protected"
    );
    edda_ingestion::finish(&mut db, &lease).await?;
    update_interest(&mut db, &interest(1000.0, 2)).await?;
    refresh_protection(&mut db).await?;
    let before = edda_catalog::retention::protection_revision(&mut db).await?;
    ensure!(
        update_interest(&mut db, &interest(0.0, 1)).await?["stale_update"] == true
            && edda_catalog::retention::protection_revision(&mut db).await? == before
    );
    ensure!(count(&mut db, "SELECT count(*) FROM edda_catalog.system_catalog").await? == 4);
    let plan = edda_cache::plan_eviction(
        &mut db,
        &[SystemId::new(ids[0])?],
        edda_catalog::retention::EvictionTier::BodyMaterials,
        1000,
    )
    .await?;
    edda_cache::execute_eviction(
        &mut db,
        plan["plan_id"].as_str().unwrap(),
        plan["catalog_generation"].as_i64().unwrap(),
    )
    .await?;
    ensure!(
        count(
            &mut db,
            "SELECT count(*) FROM edda_catalog.body_material_observation"
        )
        .await?
            == 3
            && count(
                &mut db,
                "SELECT count(*) FROM edda_catalog.system_positions"
            )
            .await?
                == 4
    );
    let admitted = admit(
        &mut db,
        &scope("mcp"),
        &policy::request(0.0, 0.0, "rehydrate-key-0001"),
    )
    .await?;
    ensure!(admitted.status == "accepted");
    ensure!(edda_ingestion::run_one(&mut db, "rehydrate-worker").await?["state"] == "complete");
    ensure!(
        count(
            &mut db,
            "SELECT count(*) FROM edda_catalog.body_material_observation"
        )
        .await?
            == 4,
        "demand did not rehydrate evicted detail"
    );
    p.allow_eviction = false;
    configure(&mut db, &p, Some(1)).await?;
    let plan = edda_cache::plan_eviction(
        &mut db,
        &[SystemId::new(ids[0])?],
        edda_catalog::retention::EvictionTier::BodyMaterials,
        1000,
    )
    .await?;
    ensure!(
        edda_cache::execute_eviction(
            &mut db,
            plan["plan_id"].as_str().unwrap(),
            plan["catalog_generation"].as_i64().unwrap()
        )
        .await
        .is_err(),
        "disabled policy permitted eviction"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL partial-source pipeline proof"]
async fn independently_prepared_systems_progress_without_full_region_source() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_cache::migrate(&mut db).await?;
    let _resources = resources::ResourceFixture::install(&mut db).await?;
    let mut p = policy::policy();
    p.requests_per_minute = 20;
    configure(&mut db, &p, None).await?;
    update_interest(&mut db, &interest(1000.0, 1)).await?;
    let empty = Extract::from_systems(
        &[
            system(42, 0.0, 0.0, Value::Null),
            system(43, 1.0, 0.0, Value::Null),
        ],
        "initial-public-points",
    )?;
    edda_catalog::load_extract(&mut db, &empty.0).await?;
    let receipt = admit(
        &mut db,
        &scope("mcp"),
        &policy::request(0.0, 10.0, "pipeline-key-0001"),
    )
    .await?;
    ensure!(receipt.phase.as_deref() == Some("waiting_for_source"));
    for id in [42, 43] {
        let full = Extract::from_system(
            system(
                id,
                (id - 42) as f64,
                0.0,
                json!([body(1, "Synthetic 1", json!([]), json!({"polonium":1}))]),
            ),
            &format!("prepared-{id}"),
        )?;
        edda_ingestion::register_prepared_source(
            &mut db,
            &edda_ingestion::PreparedSource::inspect(&full.0)?,
        )
        .await?;
        let processed = edda_ingestion::run_one(&mut db, "pipeline-worker").await?;
        ensure!(processed["state"] == "complete");
        tick(&mut db).await?;
        if id == 42 {
            ensure!(
                status(&mut db).await?["active_demands"] == 1
                    && count(
                        &mut db,
                        "SELECT count(*) FROM edda_ingestion.work WHERE state='waiting_for_source'"
                    )
                    .await?
                        == 1
            );
        }
    }
    let phase: String = sqlx::query_scalar("SELECT phase FROM edda_cache.demand WHERE id=$1")
        .bind(receipt.demand_id.as_deref())
        .fetch_one(&mut db)
        .await?;
    ensure!(phase == "processed");
    ensure!(
        count(
            &mut db,
            "SELECT count(*) FROM edda_catalog.body_material_observation"
        )
        .await?
            == 2
    );
    let mut newer = system(
        42,
        0.0,
        0.0,
        json!([body(1, "Updated 1", json!([]), json!({"polonium":2}))]),
    );
    newer["bodies"][0]["observed_at"] = json!("2026-02-01T00:00:00Z");
    let updated = Extract::from_system(newer, "updated-source-42")?;
    edda_ingestion::register_prepared_source(
        &mut db,
        &edda_ingestion::PreparedSource::inspect(&updated.0)?,
    )
    .await?;
    ensure!(
        edda_ingestion::run_one(&mut db, "pipeline-worker").await?["state"] == "complete",
        "new prepared source did not reopen active demand"
    );
    let body = edda_catalog::read::read_body(
        &mut db,
        &edda_catalog::read::SystemSelector::Address {
            system_address: edda_domain::SystemAddress::new(42),
        },
        edda_domain::GameBodyId(1),
    )
    .await?;
    ensure!(
        body["body"]["materials"][0]["percent"] == 2.0,
        "worker selected obsolete prepared source after refresh"
    );
    ensure!(
        count(&mut db, "SELECT count(*) FROM edda_cache.demand_work").await? == 2,
        "source refresh duplicated logical work"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL persisted background-priority proof"]
async fn movement_staleness_and_pins_update_bounded_background_priority() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_cache::migrate(&mut db).await?;
    let _resources = resources::ResourceFixture::install(&mut db).await?;
    let mut p = policy::policy();
    p.background_job_slots = 1;
    p.max_scope_systems = 1;
    configure(&mut db, &p, None).await?;
    let points = Extract::from_systems(
        &[
            system(42, 0.0, 0.0, Value::Null),
            system(43, 20.0, 0.0, Value::Null),
            system(44, 1000.0, 0.0, Value::Null),
        ],
        "background-points",
    )?;
    edda_catalog::load_extract(&mut db, &points.0).await?;
    let mut value = interest(0.0, 1);
    value.received_at_unix = Some(chrono::Utc::now().timestamp() as u64);
    update_interest(&mut db, &value).await?;
    let pinned: i64 =
        sqlx::query_scalar("SELECT id FROM edda_catalog.system_catalog WHERE system_address=44")
            .fetch_one(&mut db)
            .await?;
    set_pin(&mut db, SystemId::new(pinned)?, true).await?;
    ensure!(tick(&mut db).await?["background_jobs"] == 1);
    ensure!(count(&mut db,"SELECT count(*) FROM edda_ingestion.work WHERE systems=ARRAY[44]::numeric[] AND priority=100 AND state='waiting_for_source'").await?==1);
    set_pin(&mut db, SystemId::new(pinned)?, false).await?;
    tick(&mut db).await?;
    ensure!(count(&mut db,"SELECT count(*) FROM edda_ingestion.work WHERE systems=ARRAY[42]::numeric[] AND priority=35 AND state='waiting_for_source'").await?==1,"recent receipt refreshed old observed interest");
    value.confirmed_position = Some(PositionLy {
        x: 20.0,
        y: 0.0,
        z: 0.0,
    });
    value.source_revision = 2;
    value.observed_at = Some(chrono::Utc::now().to_rfc3339());
    update_interest(&mut db, &value).await?;
    tick(&mut db).await?;
    ensure!(count(&mut db,"SELECT count(*) FROM edda_ingestion.work WHERE systems=ARRAY[43]::numeric[] AND priority=75 AND state='waiting_for_source'").await?==1);
    ensure!(count(&mut db,"SELECT count(*) FROM edda_ingestion.work WHERE state='failed' AND last_error='interest_expired'").await?==2,"departed background scope kept queue influence");
    ensure!(
        edda_catalog::catalog_generation(&mut db).await? == 1,
        "priority/movement triggered source parsing"
    );
    let hydrated = Extract::from_system(
        system(
            43,
            20.0,
            0.0,
            json!([body(1, "Synthetic 1", json!([]), json!({"polonium":1}))]),
        ),
        "hydrated-nearest",
    )?;
    edda_catalog::load_extract(&mut db, &hydrated.0).await?;
    tick(&mut db).await?;
    ensure!(count(&mut db,"SELECT count(*) FROM edda_ingestion.work WHERE systems=ARRAY[42]::numeric[] AND priority=74 AND state='waiting_for_source'").await?==1,"retained nearest system hid a farther protected gap");
    Ok(())
}
