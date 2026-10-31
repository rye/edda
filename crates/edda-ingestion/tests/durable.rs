#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
use anyhow::{Result, ensure};
use common::{Extract, body};
use edda_domain::{GameBodyId, SystemAddress};
use edda_ingestion::{
    DetailTier, PreparedSource, Request, claim, enqueue, finish, mark_source_missing, migrate,
    register_prepared_source, retry, run_one, status,
};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};

fn system(id: u64) -> Value {
    json!({"system_address":id.to_string(),"name":format!("Synthetic {id}"),"position_ly":{"x":id,"y":0,"z":0},"bodies":[body(1,"Synthetic 1",json!([]),json!({"polonium":0.5}))],"observed_at":"2026-01-01T00:00:00Z","provider":"edsm"})
}
fn request(ids: &[u64], tier: DetailTier) -> Request {
    Request {
        systems: ids.iter().map(|id| SystemAddress::new(*id)).collect(),
        tier,
        priority: 50,
        reasons: ["explicit_demand".into()].into_iter().collect(),
        policy_version: "bounded-prepared-v1".into(),
        required_generation: 0,
        required_revision: 2,
        required_observed_after: None,
        retry_seconds: 3600,
        max_attempts: 2,
        max_bytes: 64 * 1024 * 1024,
        max_bodies: 100000,
    }
}
#[tokio::test]
#[ignore = "explicit disposable PostgreSQL lease expiry during checkpoint proof"]
async fn lease_expiry_during_checkpoint_rolls_back_completed_merge_and_attempt() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    migrate(&mut db).await?;
    let fixture = Extract::from_system(system(42), "late-checkpoint-source")?;
    register_prepared_source(&mut db, &PreparedSource::inspect(&fixture.0)?).await?;
    enqueue(&mut db, &request(&[42], DetailTier::BodyMaterials)).await?;
    let lease = claim(&mut db, "checkpoint-worker", 1).await?.unwrap();
    sqlx::raw_sql("CREATE FUNCTION edda_ingestion.slow_checkpoint() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_catalog.pg_sleep(1.2);RETURN NEW;END $$;CREATE TRIGGER slow_checkpoint BEFORE UPDATE ON edda_ingestion.attempt FOR EACH ROW WHEN (NEW.state='complete') EXECUTE FUNCTION edda_ingestion.slow_checkpoint();").execute(&mut db).await?;
    ensure!(
        finish(&mut db, &lease).await.is_err(),
        "expired checkpoint was published"
    );
    ensure!(
        edda_catalog::catalog_generation(&mut db).await? == 0
            && scalar(&mut db, "SELECT count(*) FROM edda_catalog.system_catalog").await? == 0
    );
    let state: String = sqlx::query_scalar("SELECT state FROM edda_ingestion.work WHERE id=$1")
        .bind(&lease.job_id)
        .fetch_one(&mut db)
        .await?;
    let checkpoint: Option<Value> =
        sqlx::query_scalar("SELECT checkpoint FROM edda_ingestion.attempt WHERE job_id=$1")
            .bind(&lease.job_id)
            .fetch_one(&mut db)
            .await?;
    ensure!(
        state == "leased" && checkpoint.is_none(),
        "failed final fence check advanced completion state"
    );
    Ok(())
}

async fn scalar(db: &mut sqlx::PgConnection, sql: &str) -> Result<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(db).await?)
}

#[test]
fn requests_and_prepared_sources_enforce_finite_limits() -> Result<()> {
    let mut r = request(&[42], DetailTier::BodyMaterials);
    r.max_bytes = 64 * 1024 * 1024 + 1;
    ensure!(r.validate().is_err());
    r.max_bytes = 1;
    r.retry_seconds = 86401;
    ensure!(r.validate().is_err());
    r.retry_seconds = 1;
    r.reasons.insert("raw journal payload".into());
    ensure!(r.validate().is_err());
    let fixture = Extract::from_system(system(42), "source")?;
    ensure!(PreparedSource::inspect(&fixture.0).is_ok());
    let mut edsm = system(43);
    edsm["observed_at"] = json!("2026-01-01 00:00:00");
    edsm["bodies"][0]["observed_at"] = json!("2026-01-01 00:00:00");
    let legacy = Extract::from_system(edsm, "legacy-edsm-timestamps")?;
    ensure!(
        PreparedSource::inspect(&legacy.0).is_ok(),
        "documented EDSM UTC date format was rejected"
    );
    std::fs::write(fixture.0.join("systems.jsonl"), b"truncated")?;
    ensure!(PreparedSource::inspect(&fixture.0).is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL durable queue/source/lease proof"]
async fn source_wait_coalescing_concurrent_claims_and_bounded_retries() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    migrate(&mut db).await?;
    migrate(&mut db).await?;
    let fixture = Extract::from_systems(&[system(42), system(43), system(44)], "durable-source")?;
    let r = request(&[42], DetailTier::BodyMaterials);
    let first = enqueue(&mut db, &r).await?;
    let repeated = enqueue(&mut db, &r).await?;
    ensure!(first["job_id"] == repeated["job_id"] && repeated["status"] == "coalesced");
    ensure!(claim(&mut db, "worker-a", 60).await?.is_none());
    ensure!(
        status(&mut db, 10).await?["counts"]["waiting_for_source"] == 1,
        "inaccessible metadata was leased"
    );
    let source = PreparedSource::inspect(&fixture.0)?;
    register_prepared_source(&mut db, &source).await?;
    enqueue(&mut db, &request(&[43], DetailTier::BodyMaterials)).await?;
    enqueue(&mut db, &request(&[44], DetailTier::BodyMaterials)).await?;
    let mut db2 = database.connect().await?;
    let (a, b) = tokio::try_join!(
        claim(&mut db, "worker-a", 60),
        claim(&mut db2, "worker-b", 60)
    )?;
    let a = a.unwrap();
    let b = b.unwrap();
    ensure!(a.job_id != b.job_id, "same durable work leased twice");
    ensure!(
        claim(&mut db, "worker-c", 60).await?.is_none(),
        "active lease budget bypassed"
    );
    ensure!(
        mark_source_missing(&mut db, source.id()).await.is_err(),
        "source retired while leased"
    );
    let revision = edda_catalog::retention::protection_revision(&mut db).await?;
    retry(&mut db, &a, "temporary_io", false).await?;
    ensure!(
        edda_catalog::retention::protection_revision(&mut db).await? > revision,
        "lease release did not invalidate retention protection"
    );
    ensure!(
        retry(&mut db, &a, "duplicate", false).await.is_err(),
        "stale retry overwrote job"
    );
    sqlx::query("UPDATE edda_ingestion.work SET available_at=clock_timestamp()-interval '1 second',priority=100 WHERE id=$1").bind(&a.job_id).execute(&mut db).await?;
    let next = claim(&mut db, "worker-c", 60).await?.unwrap();
    ensure!(next.job_id == a.job_id && next.fence > a.fence);
    ensure!(
        finish(&mut db, &a).await.is_err(),
        "stale lease published catalog"
    );
    ensure!(
        retry(&mut db, &next, "temporary_io", false).await?["state"] == "failed",
        "attempt cap not enforced"
    );
    finish(&mut db, &b).await?;
    let mut fresh = request(&[42], DetailTier::BodyMaterials);
    fresh.required_generation = 1;
    ensure!(
        enqueue(&mut db, &fresh).await?["reopened"] == true,
        "new hydration generation did not reopen work"
    );
    let leased = claim(&mut db, "worker-d", 60).await?.unwrap();
    let addresses: Vec<String> =
        sqlx::query_scalar("SELECT systems::text[] FROM edda_ingestion.work WHERE id=$1")
            .bind(&leased.job_id)
            .fetch_one(&mut db)
            .await?;
    let mut stronger = request(
        &addresses
            .iter()
            .map(|s| s.parse::<u64>().unwrap())
            .collect::<Vec<_>>(),
        DetailTier::BodyMaterials,
    );
    stronger.required_generation = 2;
    enqueue(&mut db, &stronger).await?;
    ensure!(
        finish(&mut db, &leased).await.is_err(),
        "changed requirements did not fence old worker"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL transient priority/withdrawal proof"]
async fn transient_interest_does_not_become_permanent_priority() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    migrate(&mut db).await?;
    let key_a = "a".repeat(64);
    let key_b = "b".repeat(64);
    let expiry = (chrono::Utc::now() + chrono::Duration::seconds(60)).to_rfc3339();
    let r = request(&[42], DetailTier::BodyMaterials);
    let a = edda_ingestion::enqueue_interest(&mut db, &r, &key_a, 90, &expiry).await?;
    let b = edda_ingestion::enqueue_interest(&mut db, &r, &key_b, 30, &expiry).await?;
    ensure!(a["job_id"] == b["job_id"] && b["priority"] == 90);
    edda_ingestion::withdraw_interest(&mut db, &key_a).await?;
    ensure!(scalar(&mut db, "SELECT priority::bigint FROM edda_ingestion.work").await? == 30);
    edda_ingestion::withdraw_interest(&mut db, &key_b).await?;
    ensure!(scalar(&mut db,"SELECT count(*) FROM edda_ingestion.work WHERE state='failed' AND last_error='interest_expired' AND priority=0").await?==1);
    let mut operator = r;
    operator.priority = 10;
    enqueue(&mut db, &operator).await?;
    edda_ingestion::withdraw_interest(&mut db, &key_a).await?;
    ensure!(scalar(&mut db,"SELECT count(*) FROM edda_ingestion.work WHERE state='queued' AND priority=10 AND base_priority=10 AND NOT interest_managed").await?==1,"operator demand inherited expired transient ownership");
    let request = request(&[43], DetailTier::BodyMaterials);
    edda_ingestion::enqueue_interest(&mut db, &request, &key_a, 90, &expiry).await?;
    sqlx::query(
        "UPDATE edda_ingestion.work_interest SET expires_at=clock_timestamp()-interval '1 second'",
    )
    .execute(&mut db)
    .await?;
    claim(&mut db, "worker", 60).await?;
    ensure!(scalar(&mut db,"SELECT count(*) FROM edda_ingestion.work WHERE interest_managed AND state='failed' AND last_error='interest_expired'").await?==1);
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL nested merge/crash/expired commit proof"]
async fn merge_checkpoint_and_lease_expiry_are_atomic() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    migrate(&mut db).await?;
    let fixture = Extract::from_system(system(42), "atomic-source")?;
    register_prepared_source(&mut db, &PreparedSource::inspect(&fixture.0)?).await?;
    enqueue(&mut db, &request(&[42], DetailTier::BodyMaterials)).await?;
    let lease = claim(&mut db, "worker-a", 1).await?.unwrap();
    sqlx::raw_sql("CREATE FUNCTION edda_ingestion.slow_merge() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(1.2); RETURN NEW; END $$; CREATE TRIGGER slow_merge AFTER INSERT ON edda_catalog.source_artifact FOR EACH ROW EXECUTE FUNCTION edda_ingestion.slow_merge();").execute(&mut db).await?;
    ensure!(
        finish(&mut db, &lease).await.is_err(),
        "clock-frozen transaction accepted expired lease"
    );
    ensure!(
        scalar(&mut db, "SELECT count(*) FROM edda_catalog.system_catalog").await? == 0
            && edda_catalog::catalog_generation(&mut db).await? == 0,
        "nested merge escaped outer rollback"
    );
    sqlx::raw_sql("DROP TRIGGER slow_merge ON edda_catalog.source_artifact; DROP FUNCTION edda_ingestion.slow_merge();").execute(&mut db).await?;
    // Recovery detects the crash/expired attempt without trusting worker memory.
    claim(&mut db, "worker-b", 60).await?;
    sqlx::query("UPDATE edda_ingestion.work SET available_at=clock_timestamp()-interval '1 second' WHERE id=$1").bind(&lease.job_id).execute(&mut db).await?;
    let recovered = claim(&mut db, "worker-b", 60).await?.unwrap();
    ensure!(recovered.fence > lease.fence);
    sqlx::raw_sql("CREATE FUNCTION edda_ingestion.fail_checkpoint() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.state='complete' THEN RAISE EXCEPTION 'synthetic checkpoint failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER fail_checkpoint BEFORE UPDATE ON edda_ingestion.attempt FOR EACH ROW EXECUTE FUNCTION edda_ingestion.fail_checkpoint();").execute(&mut db).await?;
    ensure!(finish(&mut db, &recovered).await.is_err());
    ensure!(
        scalar(&mut db, "SELECT count(*) FROM edda_catalog.source_artifact").await? == 0,
        "checkpoint failure published source artifact"
    );
    sqlx::raw_sql("DROP TRIGGER fail_checkpoint ON edda_ingestion.attempt; DROP FUNCTION edda_ingestion.fail_checkpoint();").execute(&mut db).await?;
    let result = finish(&mut db, &recovered).await?;
    ensure!(
        result["state"] == "complete"
            && result["checkpoint"]["scanned_bytes"].as_u64().unwrap() > 0
    );
    ensure!(scalar(&mut db, "SELECT count(*) FROM edda_catalog.system_catalog").await? == 1);
    ensure!(
        finish(&mut db, &recovered).await.is_err(),
        "completed work accepted a second commit"
    );
    ensure!(
        scalar(
            &mut db,
            "SELECT count(*) FROM edda_ingestion.attempt WHERE state='expired'"
        )
        .await?
            == 1
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL frozen admission and source replacement proof"]
async fn scoped_tiers_unknown_freshness_and_replaced_sources() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    migrate(&mut db).await?;
    let fixture = Extract::from_systems(&[system(42), system(43)], "scope-source")?;
    let source = PreparedSource::inspect(&fixture.0)?;
    register_prepared_source(&mut db, &source).await?;
    for tier in [
        DetailTier::SystemCoordinates,
        DetailTier::BodyDetails,
        DetailTier::BodyMaterials,
    ] {
        enqueue(&mut db, &request(&[42], tier)).await?;
        let result = run_one(&mut db, "worker-a").await?;
        ensure!(
            result["state"] == "complete",
            "scoped worker failed: {result}"
        );
        ensure!(
            scalar(&mut db, "SELECT count(*) FROM edda_catalog.system_catalog").await? == 1,
            "unadmitted system merged"
        );
        if tier == DetailTier::SystemCoordinates {
            ensure!(
                scalar(&mut db, "SELECT count(*) FROM edda_catalog.body_catalog").await? == 0,
                "coordinates-only job hydrated body details"
            );
        }
        if tier == DetailTier::BodyDetails {
            ensure!(
                scalar(
                    &mut db,
                    "SELECT count(*) FROM edda_catalog.body_material_observation"
                )
                .await?
                    == 0,
                "details-only job hydrated composition"
            );
            let selector = edda_catalog::read::SystemSelector::Address {
                system_address: SystemAddress::new(42),
            };
            let b = edda_catalog::read::read_body(&mut db, &selector, GameBodyId(1)).await?;
            ensure!(
                b["body"]["material_status"] == "unhydrated",
                "unadmitted composition was reported as eviction"
            );
        }
    }
    let selector = edda_catalog::read::SystemSelector::Address {
        system_address: SystemAddress::new(42),
    };
    let b = edda_catalog::read::read_body(&mut db, &selector, GameBodyId(1)).await?;
    ensure!(
        b["body"]["materials"][0]["percent"] == 0.5,
        "tier upgrade lost composition"
    );
    let mut fresh = request(&[43], DetailTier::BodyMaterials);
    fresh.required_observed_after = Some("2030-01-01T00:00:00Z".into());
    enqueue(&mut db, &fresh).await?;
    ensure!(
        claim(&mut db, "worker-a", 60).await?.is_none(),
        "old source satisfied requested freshness"
    );
    ensure!(
        scalar(
            &mut db,
            "SELECT sum(attempts)::bigint FROM edda_ingestion.work WHERE state='waiting_for_source'"
        )
        .await?
            == 0
    );
    // A different tier allows a separate request without weakening freshness.
    enqueue(&mut db, &request(&[43], DetailTier::BodyDetails)).await?;
    let file = fixture.0.join("systems.jsonl");
    let original = std::fs::read(&file)?;
    std::fs::write(&file, b"replaced source bytes\n")?;
    let result = run_one(&mut db, "worker-a").await?;
    ensure!(
        result["state"] == "waiting_for_source" && result["error_code"] == "source_missing",
        "replacement not recorded as source wait: {result}"
    );
    ensure!(
        scalar(&mut db, "SELECT count(*) FROM edda_catalog.system_catalog").await? == 1,
        "source replacement changed catalog"
    );
    std::fs::write(&file, original)?;
    register_prepared_source(&mut db, &PreparedSource::inspect(&fixture.0)?).await?;
    sqlx::query(
        "UPDATE edda_ingestion.work SET available_at=clock_timestamp()-interval '1 second'",
    )
    .execute(&mut db)
    .await?;
    ensure!(
        run_one(&mut db, "worker-a").await?["state"] == "complete",
        "source repair did not recover waiting work"
    );
    mark_source_missing(&mut db, source.id()).await?;
    ensure!(file.exists(), "source retirement deleted operator bytes");
    let failed: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.work WHERE state='failed'")
            .fetch_one(&mut db)
            .await?;
    ensure!(failed == 0);
    Ok(())
}
