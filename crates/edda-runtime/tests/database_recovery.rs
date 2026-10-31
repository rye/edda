#![cfg(unix)]
#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Context, Result, ensure};
use edda_domain::{PositionLy, RegionalSystem, SystemAddress};
use edda_ingestion::{DetailTier, PreparedSource, Request};
use edda_runtime::{RoleSet, authorize_login, configure_roles, verify_importer_service};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row, postgres::PgPoolOptions};
use std::time::{Duration, Instant};

fn request(address: u64) -> Request {
    Request {
        systems: [SystemAddress::new(address)].into_iter().collect(),
        tier: DetailTier::BodyMaterials,
        priority: 50,
        reasons: ["owned_cluster_recovery".into()].into_iter().collect(),
        policy_version: "recovery-v1".into(),
        required_generation: 0,
        required_revision: 2,
        required_observed_after: None,
        retry_seconds: 3600,
        max_attempts: 5,
        max_bytes: 1048576,
        max_bodies: 100,
    }
}
fn extract(address: u64) -> Result<common::Extract> {
    common::Extract::for_system(
        address,
        &format!("Public {address}"),
        PositionLy {
            x: address as f64,
            y: 0.,
            z: 0.,
        },
        json!([common::body(
            1,
            &format!("Public {address} 1"),
            json!([]),
            json!({"polonium":0.5})
        )]),
        &format!("isolated-recovery-{address}"),
    )
}
async fn register(
    db: &mut PgConnection,
    e: &common::Extract,
    address: u64,
    lease_seconds: u32,
) -> Result<edda_ingestion::Lease> {
    edda_ingestion::register_prepared_source(db, &PreparedSource::inspect(&e.0)?).await?;
    edda_ingestion::enqueue(db, &request(address)).await?;
    edda_ingestion::claim(db, "recovery-worker", lease_seconds)
        .await?
        .context("fixture lease missing")
}
async fn begin_apply(
    db: &mut PgConnection,
    lease: &edda_ingestion::Lease,
    e: &common::Extract,
) -> Result<()> {
    let manifest = std::fs::read_to_string(e.0.join("manifest.json"))?;
    let token: String =
        sqlx::query_scalar("SELECT edda_catalog.begin_leased_import($1,$2,$3,$4,$5)::text")
            .bind(&lease.job_id)
            .bind(lease.fence)
            .bind(&lease.worker_id)
            .bind(&lease.source_id)
            .bind(manifest)
            .fetch_one(&mut *db)
            .await?;
    let raw = std::fs::read_to_string(e.0.join("systems.jsonl"))?;
    for line in raw.split_inclusive('\n') {
        let row: RegionalSystem = serde_json::from_str(line)?;
        let normalized = serde_json::to_string(&serde_json::to_value(row.system)?)?;
        sqlx::query("SELECT edda_catalog.apply_leased_record($1::text::uuid,$2,$3)")
            .bind(&token)
            .bind(line)
            .bind(normalized)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}
async fn durable_state(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('generation',(SELECT generation FROM edda_catalog.catalog_state WHERE singleton),'systems',(SELECT jsonb_agg(jsonb_build_array(id,system_address::text) ORDER BY id) FROM edda_catalog.system_catalog),'bodies',(SELECT jsonb_agg(jsonb_build_array(id,system_id,game_body_id) ORDER BY id) FROM edda_catalog.body_catalog),'checkpoints',(SELECT jsonb_agg(jsonb_build_array(id,state,receipt) ORDER BY id) FROM edda_ingestion.work WHERE state='complete'))").fetch_one(db).await?)
}
async fn restricted(database: &IsolatedDatabase, login: &str) -> Result<PgConnection> {
    let mut db = PgConnection::connect_with(&database.options().username(login)).await?;
    verify_importer_service(&mut db).await?;
    Ok(db)
}

#[tokio::test]
#[ignore = "explicit self-owned PostgreSQL Drop cleanup and environment isolation proof"]
async fn dropping_fixture_stops_its_process_and_rejects_ambient_options() -> Result<()> {
    // Separate test-process environment; do not mutate this concurrent runner.
    let mut command = tokio::process::Command::new(std::env::current_exe()?);
    command
        .env_clear()
        .env("EDDA_ISOLATED_OPTIONS_PROBE", "1")
        .env("PGOPTIONS", "-c session_replication_role=replica")
        .args(["--ignored", "--exact", "ambient_startup_options_probe"]);
    command.kill_on_drop(true);
    let result = tokio::time::timeout(Duration::from_secs(3), command.output()).await??;
    ensure!(
        result.status.success(),
        "ambient-options refusal subprocess failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let cluster = IsolatedPostgres::start().await?;
    let root = cluster.root().to_path_buf();
    let options = cluster.options();
    let mut connection = cluster.connect().await?;
    ensure!(
        options.get_socket() == Some(&cluster.socket_dir())
            && options.get_host() == cluster.socket_dir().to_str().unwrap()
            && options.get_port() == 55432
    );
    drop(cluster);
    ensure!(!root.exists(), "owned cluster root survived Drop cleanup");
    ensure!(
        sqlx::query("SELECT 1")
            .execute(&mut connection)
            .await
            .is_err(),
        "owned child survived fixture Drop"
    );
    ensure!(
        tokio::time::timeout(Duration::from_secs(1), PgConnection::connect_with(&options))
            .await?
            .is_err(),
        "dropped private socket still accepted connections"
    );
    Ok(())
}
#[tokio::test]
#[ignore = "invoked only by the environment-isolation subprocess proof"]
async fn ambient_startup_options_probe() -> Result<()> {
    if std::env::var("EDDA_ISOLATED_OPTIONS_PROBE").as_deref() != Ok("1") {
        return Ok(());
    }
    let error = IsolatedPostgres::start()
        .await
        .err()
        .context("ambient PGOPTIONS were accepted")?;
    ensure!(error.to_string().contains("refuses inherited PGOPTIONS"));
    Ok(())
}

#[tokio::test]
#[ignore = "explicit self-owned PostgreSQL process outage/restart/cancellation/pool-pressure proof"]
async fn own_cluster_recovers_durable_state_and_rejects_partial_imports() -> Result<()> {
    let mut cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    let settings=sqlx::query("SELECT current_setting('fsync') AS fsync,current_setting('synchronous_commit') AS sync,current_setting('listen_addresses') AS listen,current_setting('max_connections') AS connections").fetch_one(&mut admin).await?;
    ensure!(
        settings.get::<String, _>("fsync") == "on"
            && settings.get::<String, _>("sync") == "on"
            && settings.get::<String, _>("listen").is_empty()
            && settings.get::<String, _>("connections") == "12"
    );
    edda_runtime::migrate(&mut admin).await?;
    let _resources = resources::ResourceFixture::install(&mut admin).await?;
    let roles = RoleSet::with_prefix(database.name());
    let login = format!("{}_login", database.name());
    configure_roles(&mut admin, &roles).await?;
    authorize_login(&mut admin, &login, "importer").await?;
    let mut importer = restricted(&database, &login).await?;
    let initial = extract(42)?;
    let lease = register(&mut importer, &initial, 42, 120).await?;
    ensure!(edda_ingestion::finish(&mut importer, &lease).await?["state"] == "complete");
    let committed = durable_state(&mut admin).await?;
    // A finite pool rejects overload and remains usable when a slot is released.
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .min_connections(0)
        .acquire_timeout(Duration::from_millis(150))
        .connect_with(database.options().username(&login))
        .await?;
    let one = pool.acquire().await?;
    let two = pool.acquire().await?;
    let started = Instant::now();
    let pressure = pool
        .acquire()
        .await
        .err()
        .context("pool exhaustion did not fail")?;
    ensure!(
        matches!(pressure, sqlx::Error::PoolTimedOut) && started.elapsed() < Duration::from_secs(1)
    );
    drop(one);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
        .fetch_one(&pool)
        .await?;
    ensure!(count == 1);
    drop(two);
    // Cancel a real in-flight import after its uncommitted public rows exist.
    let cancelled = extract(43)?;
    let pending = register(&mut importer, &cancelled, 43, 120).await?;
    let (send, receive) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut importer)
            .await?;
        let mut tx = importer.begin().await?;
        begin_apply(&mut tx, &pending, &cancelled).await?;
        send.send(pid)
            .map_err(|_| anyhow::anyhow!("cancel coordinator dropped"))?;
        let error = sqlx::query("SELECT pg_sleep(10)")
            .execute(&mut *tx)
            .await
            .err()
            .context("long query did not cancel")?;
        ensure!(
            error.as_database_error().and_then(|e| e.code()).as_deref() == Some("57014")
                && error.to_string().contains("user request"),
            "wrong cancellation: {error}"
        );
        tx.rollback().await?;
        Ok::<_, anyhow::Error>((importer, pending, cancelled))
    });
    let pid = tokio::time::timeout(Duration::from_secs(3), receive).await??;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let active:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND state='active' AND query='SELECT pg_sleep(10)')").bind(pid).fetch_one(&mut admin).await?;
        if active {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "cancelled query never became active"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let cancel: bool = sqlx::query_scalar("SELECT pg_cancel_backend($1)")
        .bind(pid)
        .fetch_one(&mut admin)
        .await?;
    ensure!(cancel);
    let (mut importer, pending, _cancelled) =
        tokio::time::timeout(Duration::from_secs(2), task).await???;
    ensure!(
        durable_state(&mut admin).await? == committed,
        "cancelled import published rows/checkpoint"
    );
    ensure!(edda_ingestion::finish(&mut importer, &pending).await?["state"] == "complete");
    let before = durable_state(&mut admin).await?;
    // A clean outage fails existing clients promptly and reconnects to the same DB.
    cluster.stop().await?;
    let outage = Instant::now();
    ensure!(
        tokio::time::timeout(
            Duration::from_secs(2),
            sqlx::query("SELECT 1").execute(&pool)
        )
        .await?
        .is_err()
    );
    ensure!(outage.elapsed() < Duration::from_secs(2));
    cluster.start_stopped().await?;
    admin = database.connect().await?;
    importer = restricted(&database, &login).await?;
    ensure!(
        durable_state(&mut admin).await? == before,
        "clean restart changed permanent IDs/checkpoints"
    );
    ensure!(
        edda_ingestion::resource_admission(&mut importer, 0, 0, 0).await?["reason"]
            == "resource_database_host_unverified"
    );
    edda_ingestion::observe_resources(&mut admin).await?;
    edda_ingestion::register_prepared_source(&mut importer, &PreparedSource::inspect(&initial.0)?)
        .await?;
    edda_ingestion::enqueue(&mut importer, &request(42)).await?;
    ensure!(
        durable_state(&mut admin).await? == before,
        "restart replay changed IDs/checkpoint"
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
        .fetch_one(&pool)
        .await?;
    ensure!(count == 2, "bounded pool failed to recover after restart");
    // Kill only this fixture process group during a second partial import. WAL
    // recovery must discard every uncommitted fact, then fence/retry its lease.
    let crash_source = extract(44)?;
    let crashed = register(&mut importer, &crash_source, 44, 2).await?;
    let mut tx = importer.begin().await?;
    begin_apply(&mut tx, &crashed, &crash_source).await?;
    cluster.crash().await?;
    drop(tx);
    cluster.start_stopped().await?;
    admin = database.connect().await?;
    importer = restricted(&database, &login).await?;
    ensure!(
        durable_state(&mut admin).await? == before,
        "crash published partial facts or lost durable state"
    );
    edda_ingestion::observe_resources(&mut admin).await?;
    tokio::time::sleep(Duration::from_millis(2100)).await;
    ensure!(
        edda_ingestion::claim(&mut importer, "after-crash", 120)
            .await?
            .is_none()
    );
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let reclaimed = edda_ingestion::claim(&mut importer, "after-crash", 120)
        .await?
        .context("crashed lease not reclaimed")?;
    ensure!(reclaimed.job_id == crashed.job_id && reclaimed.fence > crashed.fence);
    ensure!(
        edda_ingestion::finish(&mut importer, &crashed)
            .await
            .is_err(),
        "old crash fence remained authoritative"
    );
    ensure!(edda_ingestion::finish(&mut importer, &reclaimed).await?["state"] == "complete");
    let complete = durable_state(&mut admin).await?;
    ensure!(
        complete["generation"] == 3
            && complete["systems"].as_array().unwrap().len() == 3
            && complete["bodies"].as_array().unwrap().len() == 3
    );
    let bytes = cluster.footprint_bytes()?;
    ensure!(bytes <= 256 * 1024 * 1024);
    println!("isolated PostgreSQL acceptance: {bytes} bytes, fsync/synchronous_commit on, no TCP");
    pool.close().await;
    cluster.stop().await?;
    Ok(())
}
