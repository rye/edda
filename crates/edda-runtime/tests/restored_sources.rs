#![cfg(unix)]
#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Context, Result, ensure};
use edda_domain::{PositionLy, SystemAddress};
use edda_ingestion::{DetailTier, PreparedSource, Request};
use edda_runtime::{RoleSet, authorize_login, configure_roles};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};

fn request(address: u64) -> Request {
    Request {
        systems: [SystemAddress::new(address)].into_iter().collect(),
        tier: DetailTier::BodyMaterials,
        priority: 50,
        reasons: ["restore_recovery".into()].into_iter().collect(),
        policy_version: "restore-v1".into(),
        required_generation: 0,
        required_revision: 2,
        required_observed_after: None,
        retry_seconds: 3600,
        max_attempts: 3,
        max_bytes: 1048576,
        max_bodies: 100,
    }
}
fn fixture(address: u64) -> Result<common::Extract> {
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
            "Public body",
            json!([]),
            json!({"polonium":1.})
        )]),
        &format!("restore-source-{address}"),
    )
}
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL restored-source ownership/quiescence/fence proof"]
async fn restored_paths_and_physical_observations_are_invalidated_without_identity_loss()
-> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let _resources = resources::ResourceFixture::install(&mut admin).await?;
    let roles = RoleSet::with_prefix(database.name());
    let login = format!("{}_login", database.name());
    configure_roles(&mut admin, &roles).await?;
    authorize_login(&mut admin, &login, "importer").await?;
    let mut runtime = PgConnection::connect_with(&database.options().username(&login)).await?;
    ensure!(
        edda_ingestion::quiesce_restored_sources(&mut runtime)
            .await
            .is_err(),
        "service login invoked operator restore mutation"
    );
    let complete = fixture(42)?;
    let complete_source = PreparedSource::inspect(&complete.0)?;
    edda_ingestion::register_prepared_source(&mut runtime, &complete_source).await?;
    edda_ingestion::enqueue(&mut runtime, &request(42)).await?;
    let lease = edda_ingestion::claim(&mut runtime, "restore-proof", 120)
        .await?
        .context("complete lease missing")?;
    edda_ingestion::finish(&mut runtime, &lease).await?;
    let durable:Value=sqlx::query_scalar("SELECT jsonb_build_object('system',(SELECT jsonb_agg(to_jsonb(s)) FROM edda_catalog.system_catalog s),'body',(SELECT jsonb_agg(to_jsonb(b)) FROM edda_catalog.body_catalog b),'receipt',(SELECT receipt FROM edda_ingestion.work WHERE id=$1),'generation',(SELECT generation FROM edda_catalog.catalog_state WHERE singleton))").bind(&lease.job_id).fetch_one(&mut admin).await?;
    let pending = fixture(43)?;
    edda_ingestion::register_prepared_source(&mut runtime, &PreparedSource::inspect(&pending.0)?)
        .await?;
    edda_ingestion::enqueue(&mut runtime, &request(43)).await?;
    let active = edda_ingestion::claim(&mut runtime, "restore-expiry", 1)
        .await?
        .context("active lease missing")?;
    let observation: Value =
        sqlx::query_scalar("SELECT to_jsonb(o) FROM edda_ingestion.resource_observation o")
            .fetch_one(&mut admin)
            .await?;
    ensure!(edda_ingestion::restore_source_readiness(&mut admin).await?["quiescent"] == false);
    ensure!(
        edda_ingestion::quiesce_restored_sources(&mut admin)
            .await
            .is_err()
    );
    let unchanged: Value =
        sqlx::query_scalar("SELECT to_jsonb(o) FROM edda_ingestion.resource_observation o")
            .fetch_one(&mut admin)
            .await?;
    ensure!(
        observation == unchanged,
        "failed restore mutated observation"
    );
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let reservation = edda_ingestion::reserve_resources(&mut runtime, 1024, 30).await?;
    ensure!(reservation["allowed"] == true);
    ensure!(
        edda_ingestion::quiesce_restored_sources(&mut admin)
            .await
            .is_err(),
        "outstanding acquisition accepted as quiescent"
    );
    edda_ingestion::release_resources(
        &mut runtime,
        reservation["reservation_id"].as_str().unwrap().parse()?,
    )
    .await?;
    edda_ingestion::observe_resources(&mut admin).await?;
    let restored = edda_ingestion::quiesce_restored_sources(&mut admin).await?;
    ensure!(
        restored["sources_marked_missing"] == 2
            && restored["resource_observations_invalidated"] == 1
            && restored["files_deleted"] == false
    );
    let counts=sqlx::query("SELECT (SELECT count(*) FROM edda_ingestion.source_reference) AS refs,(SELECT count(*) FROM edda_ingestion.source_access WHERE state='missing') AS missing,(SELECT valid FROM edda_ingestion.resource_observation) AS valid").fetch_one(&mut admin).await?;
    ensure!(
        counts.get::<i64, _>("refs") == 2
            && counts.get::<i64, _>("missing") == 2
            && !counts.get::<bool, _>("valid")
    );
    let after:Value=sqlx::query_scalar("SELECT jsonb_build_object('system',(SELECT jsonb_agg(to_jsonb(s)) FROM edda_catalog.system_catalog s),'body',(SELECT jsonb_agg(to_jsonb(b)) FROM edda_catalog.body_catalog b),'receipt',(SELECT receipt FROM edda_ingestion.work WHERE id=$1),'generation',(SELECT generation FROM edda_catalog.catalog_state WHERE singleton))").bind(&lease.job_id).fetch_one(&mut admin).await?;
    ensure!(
        durable == after,
        "restore recovery changed permanent IDs or completed receipt"
    );
    let work = sqlx::query(
        "SELECT state,fence,worker_id,lease_until FROM edda_ingestion.work WHERE id=$1",
    )
    .bind(&active.job_id)
    .fetch_one(&mut admin)
    .await?;
    ensure!(
        work.get::<String, _>("state") == "waiting_for_source"
            && work.get::<i64, _>("fence") > active.fence
            && work.get::<Option<String>, _>("worker_id").is_none()
    );
    let expired: String =
        sqlx::query_scalar("SELECT state FROM edda_ingestion.attempt WHERE job_id=$1 AND fence=$2")
            .bind(&active.job_id)
            .bind(active.fence)
            .fetch_one(&mut admin)
            .await?;
    ensure!(expired == "expired");
    let again = edda_ingestion::quiesce_restored_sources(&mut admin).await?;
    ensure!(
        again["sources_marked_missing"] == 0
            && edda_ingestion::restore_source_readiness(&mut admin).await?["quiescent"] == true
    );
    ensure!(
        complete.0.join("systems.jsonl").is_file() && pending.0.join("systems.jsonl").is_file(),
        "restore removed prepared files"
    );
    ensure!(
        edda_ingestion::resource_admission(&mut runtime, 0, 0, 0).await?["reason"]
            == "resource_observation_unknown"
    );
    cluster.assert_storage_bound()?;
    Ok(())
}
