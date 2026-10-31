//! Real restricted-role SQL boundaries, with disposable admin-filled capacities.
#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Context, Result, ensure};
use edda_domain::SystemAddress;
use edda_ingestion::{DetailTier, PreparedSource, Request};
use edda_runtime::{RoleSet, authorize_login, configure_roles, verify_importer_service};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};

struct Boundary {
    importer: PgConnection,
    admin: PgConnection,
    source: PreparedSource,
    _extract: common::Extract,
    _database: TestDatabase,
    _resources: resources::ResourceFixture,
}
fn system(address: u64) -> Value {
    json!({"system_address":address.to_string(),"name":format!("Public {address}"),"position_ly":{"x":address,"y":0,"z":0},"observed_at":"2026-01-01T00:00:00Z","provider":"edsm","bodies":[common::body(1,"Public 1",json!([]),json!({"polonium":0.5}))]})
}
fn request(addresses: &[u64]) -> Request {
    Request {
        systems: addresses.iter().copied().map(SystemAddress::new).collect(),
        tier: DetailTier::BodyMaterials,
        priority: 50,
        reasons: ["bounds_test".into()].into_iter().collect(),
        policy_version: "bounds-v1".into(),
        required_generation: 0,
        required_revision: 2,
        required_observed_after: None,
        retry_seconds: 3600,
        max_attempts: 3,
        max_bytes: 67108864,
        max_bodies: 100000,
    }
}
impl Boundary {
    async fn new() -> Result<Self> {
        let mut database = TestDatabase::create().await?;
        let roles = RoleSet::with_prefix(database.name());
        let login = format!("{}_importer_login", database.name());
        let mut cleanup = roles.names();
        cleanup.push(login.clone());
        database.register_role_cleanup(cleanup)?;
        let mut admin = database.connect().await?;
        edda_runtime::migrate(&mut admin).await?;
        let resource_fixture = resources::ResourceFixture::install(&mut admin).await?;
        configure_roles(&mut admin, &roles).await?;
        authorize_login(&mut admin, &login, "importer").await?;
        let mut importer = PgConnection::connect_with(&database.options().username(&login)).await?;
        verify_importer_service(&mut importer).await?;
        let extract = common::Extract::from_systems(
            &[system(42), system(43), system(44)],
            "importer-bounds-source",
        )?;
        let source = PreparedSource::inspect(&extract.0)?;
        edda_ingestion::register_prepared_source(&mut importer, &source).await?;
        Ok(Self {
            importer,
            admin,
            source,
            _extract: extract,
            _database: database,
            _resources: resource_fixture,
        })
    }
    async fn source_fill(&mut self, count: i32, byte_cap: bool) -> Result<()> {
        // Only this disposable operator fixture bypasses runtime validation.
        // Filler sources have no access rows/scopes and cannot be leased.
        sqlx::query("INSERT INTO edda_ingestion.source_reference(id,provider,manifest_sha256,output_sha256,upstream_sha256,normalizer_revision,manifest,bytes,systems,bodies) SELECT pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to('bounds-source:'||n::text,'UTF8')),'hex'),s.provider,s.manifest_sha256,s.output_sha256,s.upstream_sha256,s.normalizer_revision,s.manifest,CASE WHEN $3 THEN CASE WHEN n<64 THEN 67108864 ELSE 67108864-s.bytes END ELSE 1 END,s.systems,s.bodies FROM edda_ingestion.source_reference s CROSS JOIN pg_catalog.generate_series(1,$2) n WHERE s.id=$1")
            .bind(self.source.id()).bind(count).bind(byte_cap).execute(&mut self.admin).await?;
        Ok(())
    }
    async fn clear_source_fill(&mut self) -> Result<()> {
        sqlx::query("DELETE FROM edda_ingestion.source_reference WHERE id<>$1")
            .bind(self.source.id())
            .execute(&mut self.admin)
            .await?;
        Ok(())
    }
}
async fn denied(db: &mut PgConnection, statement: &str, id: &str) -> Result<String> {
    let mut tx = db.begin().await?;
    let error = sqlx::query(statement)
        .bind(id)
        .execute(&mut *tx)
        .await
        .err();
    tx.rollback().await?;
    let error = error.context("restricted SQL unexpectedly succeeded")?;
    Ok(error
        .as_database_error()
        .context("expected a PostgreSQL denial")?
        .message()
        .to_owned())
}

async fn direct_source_insert(
    db: &mut PgConnection,
    source: &PreparedSource,
    extract: &common::Extract,
) -> Result<Option<String>> {
    let raw = std::fs::read(extract.0.join("manifest.json"))?;
    let manifest: Value = serde_json::from_slice(&raw)?;
    let manifest_hash = format!("{:x}", Sha256::digest(&raw));
    let bytes = i64::try_from(std::fs::metadata(extract.0.join("systems.jsonl"))?.len())?;
    let mut tx = db.begin().await?;
    let error=sqlx::query("INSERT INTO edda_ingestion.source_reference(id,provider,manifest_sha256,output_sha256,upstream_sha256,normalizer_revision,manifest,bytes,systems,bodies) VALUES($1,$2,$3,$4,$5,2,$6,$7,ARRAY[42,43,44]::numeric[],3)")
        .bind(source.id()).bind(manifest["source"].as_str().unwrap()).bind(manifest_hash).bind(manifest["output_sha256"].as_str().unwrap()).bind(manifest["source_sha256"].as_str().unwrap()).bind(&manifest).bind(bytes).execute(&mut *tx).await.err();
    tx.rollback().await?;
    Ok(error.map(|e| e.to_string()))
}

async fn direct_work_insert(db: &mut PgConnection, template: &str) -> Result<Option<String>> {
    let mut tx = db.begin().await?;
    let error=sqlx::query("INSERT INTO edda_ingestion.work(id,request_key,systems,tier,priority,reasons,policy_version,required_generation,required_revision,state,max_attempts,retry_deadline,max_bytes,max_bodies) SELECT $2,edda_ingestion.work_key(ARRAY['43'],w.tier),ARRAY[43]::numeric[],w.tier,w.priority,w.reasons,w.policy_version,w.required_generation,w.required_revision,'queued',w.max_attempts,w.retry_deadline,w.max_bytes,w.max_bodies FROM edda_ingestion.work w WHERE w.id=$1")
        .bind(template).bind(uuid::Uuid::new_v4().to_string()).execute(&mut *tx).await.err();
    tx.rollback().await?;
    Ok(error.map(|e| e.to_string()))
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL importer registry row/byte capacity and immutable source proof"]
async fn source_registry_row_and_byte_caps_reject_new_identity_but_preserve_retries() -> Result<()>
{
    let mut boundary = Boundary::new().await?;
    let second = common::Extract::from_systems(
        &[system(42), system(43), system(44)],
        "importer-bounds-second-source",
    )?;
    let source = PreparedSource::inspect(&second.0)?;
    ensure!(source.id() != boundary.source.id());
    let mut positive = boundary.importer.begin().await?;
    edda_ingestion::register_prepared_source(&mut positive, &source).await?;
    positive.rollback().await?;
    ensure!(
        direct_source_insert(&mut boundary.importer, &source, &second)
            .await?
            .is_none(),
        "valid direct source INSERT was unavailable before capacity test"
    );
    boundary.source_fill(4095, false).await?;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.source_reference")
        .fetch_one(&mut boundary.admin)
        .await?;
    ensure!(
        rows == 4096,
        "registry row fixture did not reach exact capacity"
    );
    let error = edda_ingestion::register_prepared_source(&mut boundary.importer, &source)
        .await
        .err()
        .context("row capacity did not reject a new source")?;
    ensure!(
        format!("{error:#}").contains("source registry capacity reached"),
        "wrong row-cap denial: {error:#}"
    );
    let direct = direct_source_insert(&mut boundary.importer, &source, &second)
        .await?
        .context("direct INSERT bypassed source row cap")?;
    ensure!(
        direct.contains("source registry row/byte capacity reached"),
        "wrong direct row-cap error: {direct}"
    );
    edda_ingestion::register_prepared_source(&mut boundary.importer, &boundary.source).await?;
    boundary.clear_source_fill().await?;
    boundary.source_fill(64, true).await?;
    let bytes: i64 =
        sqlx::query_scalar("SELECT sum(bytes)::bigint FROM edda_ingestion.source_reference")
            .fetch_one(&mut boundary.admin)
            .await?;
    ensure!(
        bytes == 4294967296,
        "registry byte fixture did not reach exact capacity"
    );
    let error = edda_ingestion::register_prepared_source(&mut boundary.importer, &source)
        .await
        .err()
        .context("byte capacity did not reject a new source")?;
    ensure!(
        format!("{error:#}").contains("exceeds 4 GiB byte budget"),
        "wrong byte-cap denial: {error:#}"
    );
    let direct = direct_source_insert(&mut boundary.importer, &source, &second)
        .await?
        .context("direct INSERT bypassed source byte cap")?;
    ensure!(
        direct.contains("source registry row/byte capacity reached"),
        "wrong direct byte-cap error: {direct}"
    );
    edda_ingestion::register_prepared_source(&mut boundary.importer, &boundary.source).await?;
    ensure!(
        !denied(
            &mut boundary.importer,
            "UPDATE edda_ingestion.source_reference SET manifest='{}'::jsonb WHERE id=$1",
            boundary.source.id()
        )
        .await?
        .is_empty()
    );
    ensure!(
        !denied(
            &mut boundary.importer,
            "DELETE FROM edda_ingestion.source_reference WHERE id=$1",
            boundary.source.id()
        )
        .await?
        .is_empty()
    );
    let facts: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
        .fetch_one(&mut boundary.admin)
        .await?;
    ensure!(
        facts == 0,
        "registry capacity checks promoted staged source data"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL importer work row cap, lease concurrency, fencing and finalization proof"]
async fn work_capacity_and_lease_transitions_remain_bounded_under_direct_sql() -> Result<()> {
    let mut boundary = Boundary::new().await?;
    let first = edda_ingestion::enqueue(&mut boundary.importer, &request(&[42])).await?;
    let first_id = first["job_id"]
        .as_str()
        .context("job identity missing")?
        .to_owned();
    ensure!(
        direct_work_insert(&mut boundary.importer, &first_id)
            .await?
            .is_none(),
        "valid direct work INSERT unavailable before capacity test"
    );
    // Every filler satisfies table constraints but is deliberately operator-only
    // metadata. Runtime is tested against its own valid new request afterward.
    sqlx::query("INSERT INTO edda_ingestion.work(id,request_key,systems,tier,priority,reasons,policy_version,required_generation,required_revision,state,max_attempts,retry_deadline,max_bytes,max_bodies) SELECT 'bounds-work-'||n::text,pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to('bounds-work:'||n::text,'UTF8')),'hex'),ARRAY[(1000+n)::numeric],w.tier,w.priority,w.reasons,w.policy_version,w.required_generation,w.required_revision,'queued',w.max_attempts,w.retry_deadline,w.max_bytes,w.max_bodies FROM edda_ingestion.work w CROSS JOIN pg_catalog.generate_series(1,8191) n WHERE w.id=$1").bind(&first_id).execute(&mut boundary.admin).await?;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.work")
        .fetch_one(&mut boundary.admin)
        .await?;
    ensure!(
        rows == 8192,
        "work fixture did not reach exact row capacity"
    );
    let direct = direct_work_insert(&mut boundary.importer, &first_id)
        .await?
        .context("direct INSERT bypassed work row cap")?;
    ensure!(
        direct.contains("work history capacity reached"),
        "wrong direct work-cap error: {direct}"
    );
    let error = edda_ingestion::enqueue(&mut boundary.importer, &request(&[43]))
        .await
        .err()
        .context("work row cap admitted new work")?;
    ensure!(
        format!("{error:#}").contains("work history capacity reached"),
        "wrong work-cap denial: {error:#}"
    );
    ensure!(
        edda_ingestion::enqueue(&mut boundary.importer, &request(&[42])).await?["status"]
            == "coalesced",
        "at-capacity retry lost existing identity"
    );
    sqlx::query("DELETE FROM edda_ingestion.work WHERE id<>$1")
        .bind(&first_id)
        .execute(&mut boundary.admin)
        .await?;
    edda_ingestion::enqueue(&mut boundary.importer, &request(&[43])).await?;
    let third = edda_ingestion::enqueue(&mut boundary.importer, &request(&[44])).await?;
    let third_id = third["job_id"].as_str().unwrap();
    let a = edda_ingestion::claim(&mut boundary.importer, "bounds-worker-a", 120)
        .await?
        .context("first bounded lease missing")?;
    let b = edda_ingestion::claim(&mut boundary.importer, "bounds-worker-b", 120)
        .await?
        .context("second bounded lease missing")?;
    ensure!(a.job_id != b.job_id);
    ensure!(
        edda_ingestion::claim(&mut boundary.importer, "bounds-worker-c", 120)
            .await?
            .is_none(),
        "third active lease exceeded concurrency"
    );
    let mut tx = boundary.importer.begin().await?;
    let error=sqlx::query("UPDATE edda_ingestion.work SET state='leased',fence=fence+1,attempts=attempts+1,source_id=$2,worker_id='bounds-worker-c',lease_until=clock_timestamp()+interval '120 seconds' WHERE id=$1").bind(third_id).bind(boundary.source.id()).execute(&mut *tx).await.err();
    tx.rollback().await?;
    ensure!(
        error
            .context("direct SQL admitted third active lease")?
            .to_string()
            .contains("lease exceeds bounded capacity or source capability")
    );
    for statement in [
        "UPDATE edda_ingestion.work SET lease_until=clock_timestamp()+interval '301 seconds' WHERE id=$1",
        "UPDATE edda_ingestion.work SET worker_id='another-worker' WHERE id=$1",
        "UPDATE edda_ingestion.work SET fence=fence+1 WHERE id=$1",
        "UPDATE edda_ingestion.work SET attempts=0 WHERE id=$1",
        "UPDATE edda_ingestion.work SET max_attempts=5 WHERE id=$1",
        "UPDATE edda_ingestion.work SET max_bytes=max_bytes+1 WHERE id=$1",
        "UPDATE edda_ingestion.work SET systems=ARRAY[999]::numeric[] WHERE id=$1",
        "UPDATE edda_ingestion.work SET state='complete',receipt='{}'::jsonb,worker_id=NULL,lease_until=NULL WHERE id=$1",
    ] {
        ensure!(
            !denied(&mut boundary.importer, statement, &a.job_id)
                .await?
                .is_empty()
        );
    }
    let retirement =
        edda_ingestion::mark_source_missing(&mut boundary.importer, boundary.source.id()).await;
    ensure!(
        retirement.is_err(),
        "runtime retired an actively leased source"
    );
    // A primary-key change is also retirement of the old access identity.
    // Give the FK a real target with no access row, so only the immutable-key
    // guard can reject this operation (not a missing-FK or duplicate-PK error).
    let other_source:String=sqlx::query_scalar("INSERT INTO edda_ingestion.source_reference(id,provider,manifest_sha256,output_sha256,upstream_sha256,normalizer_revision,manifest,bytes,systems,bodies) SELECT pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to('bounds-access-rekey','UTF8')),'hex'),provider,manifest_sha256,output_sha256,upstream_sha256,normalizer_revision,manifest,bytes,systems,bodies FROM edda_ingestion.source_reference WHERE id=$1 RETURNING id").bind(boundary.source.id()).fetch_one(&mut boundary.admin).await?;
    sqlx::query(
        "UPDATE edda_ingestion.source_access SET checked_at=clock_timestamp() WHERE source_id=$1",
    )
    .bind(boundary.source.id())
    .execute(&mut boundary.importer)
    .await?;
    let mut rekey = boundary.importer.begin().await?;
    let error =
        sqlx::query("UPDATE edda_ingestion.source_access SET source_id=$2 WHERE source_id=$1")
            .bind(boundary.source.id())
            .bind(other_source)
            .execute(&mut *rekey)
            .await
            .err();
    rekey.rollback().await?;
    ensure!(
        error
            .context("runtime rekeyed actively leased source access")?
            .as_database_error()
            .and_then(|e| e.code())
            .as_deref()
            == Some("P0001"),
        "source access rekey was not refused by its invariant"
    );
    let mut stale = a.clone();
    stale.fence += 1;
    ensure!(
        edda_ingestion::retry(&mut boundary.importer, &stale, "synthetic_retry", false)
            .await
            .is_err(),
        "stale lease rewrote durable work"
    );
    edda_ingestion::retry(&mut boundary.importer, &a, "synthetic_retry", false).await?;
    edda_ingestion::retry(&mut boundary.importer, &b, "synthetic_retry", false).await?;
    // Prove the finite lease-duration check separately from concurrency/frozen
    // lease checks on a new transition, with all other requirements unchanged.
    let mut tx = boundary.importer.begin().await?;
    let error=sqlx::query("UPDATE edda_ingestion.work SET state='leased',fence=fence+1,attempts=attempts+1,source_id=$2,worker_id='bounds-worker-c',lease_until=clock_timestamp()+interval '301 seconds' WHERE id=$1").bind(third_id).bind(boundary.source.id()).execute(&mut *tx).await.err();
    tx.rollback().await?;
    ensure!(
        error
            .context("direct SQL admitted an overlong new lease")?
            .to_string()
            .contains("lease exceeds bounded capacity or source capability")
    );
    let active: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.work WHERE state='leased'")
            .fetch_one(&mut boundary.admin)
            .await?;
    ensure!(active == 0);
    let facts: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
        .fetch_one(&mut boundary.admin)
        .await?;
    ensure!(facts == 0, "fabricated completion published public facts");
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL importer attempt history cap and checkpoint proof"]
async fn attempt_history_capacity_and_fabricated_checkpoints_are_closed() -> Result<()> {
    let mut boundary = Boundary::new().await?;
    edda_ingestion::enqueue(&mut boundary.importer, &request(&[42])).await?;
    let lease = edda_ingestion::claim(&mut boundary.importer, "bounds-worker", 120)
        .await?
        .context("positive lease missing")?;
    let complete=denied(&mut boundary.importer,"UPDATE edda_ingestion.attempt SET state='complete',checkpoint='{}'::jsonb,finished_at=clock_timestamp() WHERE job_id=$1",&lease.job_id).await?;
    ensure!(complete.contains("attempt checkpoint requires matching catalog publication"));
    sqlx::query("INSERT INTO edda_ingestion.attempt(job_id,fence,source_id,worker_id,state,finished_at,error_code) SELECT $1,n,$2,'historical-worker','failed',clock_timestamp(),'synthetic_history' FROM pg_catalog.generate_series(2,128) n").bind(&lease.job_id).bind(boundary.source.id()).execute(&mut boundary.admin).await?;
    let history: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.attempt WHERE job_id=$1")
            .bind(&lease.job_id)
            .fetch_one(&mut boundary.admin)
            .await?;
    ensure!(
        history == 128,
        "attempt history fixture did not reach exact capacity"
    );
    // Move only this synthetic operator fixture to a matching unused fence,
    // so a unique-key or mismatched-lease rejection cannot mask the count cap.
    sqlx::query("UPDATE edda_ingestion.work SET fence=129 WHERE id=$1")
        .bind(&lease.job_id)
        .execute(&mut boundary.admin)
        .await?;
    let mut tx = boundary.importer.begin().await?;
    let error=sqlx::query("INSERT INTO edda_ingestion.attempt(job_id,fence,source_id,worker_id,state) VALUES($1,129,$2,'bounds-worker','running')").bind(&lease.job_id).bind(boundary.source.id()).execute(&mut *tx).await.err();
    tx.rollback().await?;
    let error = error.context("runtime exceeded attempt history capacity")?;
    ensure!(
        error.as_database_error().and_then(|e| e.code()).as_deref() == Some("P0001"),
        "attempt cap was hidden by an unrelated SQL error: {error}"
    );
    ensure!(
        error
            .to_string()
            .contains("attempt must match current bounded lease")
    );
    ensure!(
        edda_ingestion::finish(&mut boundary.importer, &lease)
            .await
            .is_err(),
        "old fence published after operator fixture advanced it"
    );
    let final_history: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.attempt WHERE job_id=$1")
            .bind(&lease.job_id)
            .fetch_one(&mut boundary.admin)
            .await?;
    ensure!(final_history == 128);
    let facts: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
        .fetch_one(&mut boundary.admin)
        .await?;
    ensure!(facts == 0);
    Ok(())
}
