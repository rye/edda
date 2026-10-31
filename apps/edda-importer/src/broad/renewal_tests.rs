//! Controlled worker waits, not a source-throughput benchmark or fake clock.
use super::*;
#[path = "../../../../crates/edda-cache/tests/support/mod.rs"]
#[allow(dead_code)]
mod cache_fixture;
#[path = "../../../../crates/edda-ingestion/tests/common/resources.rs"]
#[allow(dead_code)]
mod resources;
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
struct Fixture {
    db: PgConnection,
    database: IsolatedDatabase,
    _cluster: IsolatedPostgres,
    _resource: resources::ResourceFixture,
    guard: Arc<AcquisitionReservation>,
}
async fn setup() -> Result<Fixture> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    let resource = resources::ResourceFixture::install(&mut db).await?;
    let guard = Arc::new(
        edda_ingestion::begin_renewable_acquisition(
            &mut db,
            &resource.policy.source_root.join("report"),
            &resource.policy.staging_root.join("stage"),
            1048576,
            2,
            8,
        )
        .await?,
    );
    Ok(Fixture {
        db,
        database,
        _cluster: cluster,
        _resource: resource,
        guard,
    })
}
fn bounded_wait(guard: &AcquisitionReservation) -> Result<()> {
    // Deliberate fixture wait spans one short TTL. Check the actual monotonic
    // guard in small increments so cancellation is cooperative and measurable.
    for _ in 0..155 {
        guard.check_live()?;
        std::thread::sleep(Duration::from_millis(20));
    }
    guard.check_live()
}
async fn renewed(db: &mut PgConnection, id: Uuid) -> Result<()> {
    let fence: i64 = sqlx::query_scalar(
        "SELECT renewal_fence FROM edda_ingestion.resource_reservation WHERE id=$1::text::uuid",
    )
    .bind(id.to_string())
    .fetch_one(db)
    .await?;
    ensure!(
        fence >= 2,
        "worker wait did not exercise actual short-TTL renewal"
    );
    Ok(())
}
#[tokio::test]
#[ignore = "owned isolated renewal timer remains active while initial blocking witness-style worker is pending"]
async fn renewable_hash_worker_wait_services_real_lease() -> Result<()> {
    let mut f = setup().await?;
    let producer = f.guard.clone();
    wait_worker(
        &mut f.db,
        &f.guard,
        tokio::task::spawn_blocking(move || bounded_wait(&producer)),
    )
    .await?;
    renewed(&mut f.db, f.guard.id()).await?;
    f.guard.check_live()?;
    Ok(())
}
#[tokio::test]
#[ignore = "owned isolated renewal timer remains active while parser receiver has no completed record"]
async fn renewable_parser_receiver_wait_services_real_lease() -> Result<()> {
    let mut f = setup().await?;
    edda_cache::configure(&mut f.db, &cache_fixture::policy(), None).await?;
    edda_cache::update_interest(
        &mut f.db,
        &edda_domain::CoarseInterest {
            schema_version: 1,
            commander_id: edda_domain::CommanderId::new("synthetic")?,
            source_generation: "b".repeat(64),
            source_revision: 1,
            confirmed_position: Some(edda_domain::PositionLy {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            }),
            observed_at: None,
            received_at_unix: Some(100),
            transport_gap: false,
        },
    )
    .await?;
    let plan = Plan {
        schema_version: 1,
        selection: serde_json::to_value(edda_cache::freeze_scan_selection(&mut f.db).await?)?,
        limits: Limits::default(),
        resource_policy_revision: f.guard.policy_revision(),
    };
    let mut run = broad::begin(&mut f.db, &"a".repeat(64), 3, Some(&plan), None, &f.guard).await?;
    let (sender, receiver) = mpsc::channel(1);
    let producer = f.guard.clone();
    let worker = tokio::task::spawn_blocking(move || {
        bounded_wait(&producer)?;
        drop(sender);
        Ok::<_, anyhow::Error>(())
    });
    let stage = f.guard.staging_target().to_owned();
    consume(&mut f.db, &mut run, &f.guard, &stage, 0, receiver).await?;
    worker.await??;
    ensure!(
        run.progress.committed_records == 0,
        "empty receiver wait fabricated a source record"
    );
    renewed(&mut f.db, f.guard.id()).await?;
    Ok(())
}
#[tokio::test]
#[ignore = "owned isolated async owner cancellation terminalizes producer clone and preserves SQL reservation"]
async fn renewable_async_cancellation_keeps_commitment_and_stops_producer() -> Result<()> {
    let f = setup().await?;
    let id = f.guard.id();
    let guard = f.guard.clone();
    let done = Arc::new(AtomicBool::new(false));
    let finished = done.clone();
    let mut db = f.db;
    let owner = tokio::spawn(async move {
        let _cancellation = CancelOnDrop(guard.clone());
        let producer = guard.clone();
        let worker = tokio::task::spawn_blocking(move || {
            let result = bounded_wait(&producer);
            finished.store(true, Ordering::Release);
            result
        });
        wait_worker(&mut db, &guard, worker).await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    owner.abort();
    let _ = owner.await;
    ensure!(
        f.guard.check_live().is_err(),
        "cancelled async owner left cloned producer lease live"
    );
    tokio::time::timeout(Duration::from_secs(1), async {
        while !done.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    let mut db = f.database.connect().await?;
    let retained: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM edda_ingestion.resource_reservation WHERE id=$1::text::uuid)",
    )
    .bind(id.to_string())
    .fetch_one(&mut db)
    .await?;
    ensure!(retained);
    Ok(())
}
