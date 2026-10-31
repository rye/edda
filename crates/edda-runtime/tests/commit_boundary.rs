//! Explicitly distinguish deferred-trigger timing from a protected COMMIT gate.
#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Context, Result, ensure};
use edda_domain::{PositionLy, RegionalSystem, SystemAddress};
use edda_ingestion::{DetailTier, Lease, PreparedSource, Request};
use edda_runtime::{RoleSet, authorize_login, configure_roles, verify_importer_service};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

struct Fixture {
    importer: PgConnection,
    admin: PgConnection,
    lease: Lease,
    lease_until: String,
    extract: common::Extract,
    _database: TestDatabase,
    _resources: resources::ResourceFixture,
}
impl Fixture {
    async fn new(guarded: bool, seconds: u32) -> Result<Self> {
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
        if !guarded {
            // Reproduce the former ordinary-deferred-trigger implementation in
            // this new disposable database only. Preserve all other validation,
            // function ownership/path/ACLs and application code.
            let current:String=sqlx::query_scalar("SELECT pg_catalog.pg_get_functiondef('edda_retention.validate_import_commit()'::pg_catalog.regprocedure)").fetch_one(&mut admin).await?;
            let removed = current
                .lines()
                .filter(|line| line.contains("IF pg_catalog.current_query() !~*"))
                .count();
            ensure!(
                removed == 1,
                "test requires exactly one existing COMMIT gate"
            );
            let original = current
                .lines()
                .filter(|line| !line.contains("IF pg_catalog.current_query() !~*"))
                .collect::<Vec<_>>()
                .join("\n");
            sqlx::raw_sql(&original).execute(&mut admin).await?;
        }
        let mut importer = PgConnection::connect_with(&database.options().username(&login)).await?;
        verify_importer_service(&mut importer).await?;
        let extract = common::Extract::for_system(
            42,
            "Commit boundary",
            PositionLy {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            json!([common::body(
                1,
                "Commit boundary 1",
                json!([]),
                json!({"polonium":0.5})
            )]),
            "commit-boundary-source",
        )?;
        let source = PreparedSource::inspect(&extract.0)?;
        edda_ingestion::register_prepared_source(&mut importer, &source).await?;
        let request = Request {
            systems: [SystemAddress::new(42)].into_iter().collect(),
            tier: DetailTier::BodyMaterials,
            priority: 50,
            reasons: ["commit_boundary".into()].into_iter().collect(),
            policy_version: "commit-boundary-v1".into(),
            required_generation: 0,
            required_revision: 2,
            required_observed_after: None,
            retry_seconds: 3600,
            max_attempts: 3,
            max_bytes: 1048576,
            max_bodies: 100,
        };
        edda_ingestion::enqueue(&mut importer, &request).await?;
        let lease = edda_ingestion::claim(&mut importer, "commit-worker", seconds)
            .await?
            .context("positive lease missing")?;
        let lease_until =
            sqlx::query_scalar("SELECT lease_until::text FROM edda_ingestion.work WHERE id=$1")
                .bind(&lease.job_id)
                .fetch_one(&mut importer)
                .await?;
        Ok(Self {
            importer,
            admin,
            lease,
            lease_until,
            extract,
            _database: database,
            _resources: resource_fixture,
        })
    }
}

async fn finished_checkpoint(
    db: &mut PgConnection,
    lease: &Lease,
    extract: &common::Extract,
) -> Result<Value> {
    let manifest = std::fs::read_to_string(extract.0.join("manifest.json"))?;
    let meta: Value = serde_json::from_str(&manifest)?;
    let token: String =
        sqlx::query_scalar("SELECT edda_catalog.begin_leased_import($1,$2,$3,$4,$5)::text")
            .bind(&lease.job_id)
            .bind(lease.fence)
            .bind(&lease.worker_id)
            .bind(&lease.source_id)
            .bind(manifest)
            .fetch_one(&mut *db)
            .await?;
    let raw = std::fs::read_to_string(extract.0.join("systems.jsonl"))?;
    for line in raw.split_inclusive('\n') {
        let record: RegionalSystem = serde_json::from_str(line)?;
        let normalized = serde_json::to_string(&serde_json::to_value(record.system)?)?;
        sqlx::query("SELECT edda_catalog.apply_leased_record(($1::text)::uuid,$2,$3)")
            .bind(&token)
            .bind(line)
            .bind(normalized)
            .execute(&mut *db)
            .await?;
    }
    let receipt: Value =
        sqlx::query_scalar("SELECT edda_catalog.finish_leased_import(($1::text)::uuid,$2)")
            .bind(&token)
            .bind(meta["output_sha256"].as_str().unwrap())
            .fetch_one(&mut *db)
            .await?;
    sqlx::query("UPDATE edda_ingestion.work SET state='complete',receipt=$2,worker_id=NULL,lease_until=NULL WHERE id=$1").bind(&lease.job_id).bind(&receipt).execute(&mut *db).await?;
    sqlx::query("UPDATE edda_ingestion.attempt SET state='complete',checkpoint=$3,finished_at=clock_timestamp() WHERE job_id=$1 AND fence=$2").bind(&lease.job_id).bind(lease.fence).bind(&receipt).execute(db).await?;
    Ok(receipt)
}

async fn scenario(guarded: bool, reopen: bool) -> Result<()> {
    let mut fixture = Fixture::new(guarded, if reopen { 30 } else { 2 }).await?;
    let mut tx = fixture.importer.begin().await?;
    finished_checkpoint(&mut tx, &fixture.lease, &fixture.extract).await?;
    sqlx::query("SAVEPOINT force_validation")
        .execute(&mut *tx)
        .await?;
    let forced = sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
        .execute(&mut *tx)
        .await;
    if guarded {
        ensure!(
            forced.as_ref().is_err_and(|e| e
                .to_string()
                .contains("final validation requires explicit COMMIT")),
            "guard allowed early deferred validation"
        );
        // Recover the failed statement, retaining the already completed import
        // and checkpoint before the savepoint. The pending session must survive.
        sqlx::query("ROLLBACK TO SAVEPOINT force_validation")
            .execute(&mut *tx)
            .await?;
    } else {
        forced.context("unguarded baseline failed to force deferred validation")?;
    }
    sqlx::query("RELEASE SAVEPOINT force_validation")
        .execute(&mut *tx)
        .await?;
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_retention.import_session")
        .fetch_one(&mut fixture.admin)
        .await?;
    ensure!(
        sessions == 0,
        "uncommitted import session became externally visible"
    );
    if reopen {
        sqlx::query("UPDATE edda_ingestion.work SET state='queued',required_generation=required_generation+1,fence=fence+1,attempts=0,receipt=NULL,available_at=clock_timestamp() WHERE id=$1").bind(&fixture.lease.job_id).execute(&mut *tx).await?;
    } else {
        // Sleep against the server's actual saved deadline, not an edited clock.
        sqlx::query("SELECT pg_catalog.pg_sleep(greatest(0::double precision,extract(epoch FROM (($1::text)::timestamptz-clock_timestamp()))::double precision)+0.05)").bind(&fixture.lease_until).execute(&mut *tx).await?;
        let expired: bool = sqlx::query_scalar("SELECT clock_timestamp()>=($1::text)::timestamptz")
            .bind(&fixture.lease_until)
            .fetch_one(&mut *tx)
            .await?;
        ensure!(expired, "test did not cross the real lease deadline");
    }
    let committed = tx.commit().await;
    let generation = edda_catalog::catalog_generation(&mut fixture.admin).await?;
    let facts: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
        .fetch_one(&mut fixture.admin)
        .await?;
    let state: String = sqlx::query_scalar("SELECT state FROM edda_ingestion.work WHERE id=$1")
        .bind(&fixture.lease.job_id)
        .fetch_one(&mut fixture.admin)
        .await?;
    if guarded {
        let error = committed
            .err()
            .context("outer COMMIT bypassed final clock/fence validation")?;
        ensure!(
            error
                .to_string()
                .contains("final import checkpoint/fence/source/deadline changed"),
            "outer COMMIT failed for an unrelated reason: {error}"
        );
        ensure!(
            generation == 0 && facts == 0 && state == "leased",
            "failed guarded commit published rows or checkpoint"
        );
    } else {
        committed.context("unguarded baseline did not demonstrate the timing gap")?;
        ensure!(
            generation == 1 && facts == 1 && state == if reopen { "queued" } else { "complete" },
            "unguarded baseline did not publish after forced session deletion"
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL early constraint forcing, savepoint recovery and outer-COMMIT fence proof"]
async fn forced_deferred_validation_cannot_skip_final_plain_commit_checks() -> Result<()> {
    for guarded in [false, true] {
        for reopen in [false, true] {
            scenario(guarded, reopen).await?;
        }
    }
    Ok(())
}
