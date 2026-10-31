//! Explicit short-TTL renewal proof; no production clocks or large source caps.
#![cfg(unix)]
#[path = "../../../crates/edda-cache/tests/support/mod.rs"]
#[allow(dead_code)]
mod cache_fixture;
#[path = "../../../crates/edda-ingestion/tests/common/resources.rs"]
#[allow(dead_code)]
mod resources;
use anyhow::{Result, ensure};
use edda_domain::{CoarseInterest, CommanderId, PositionLy};
use edda_ingestion::*;
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::process::Command;
struct Fixture {
    db: PgConnection,
    database: IsolatedDatabase,
    cluster: IsolatedPostgres,
    resource: resources::ResourceFixture,
}
impl Fixture {
    async fn new() -> Result<Self> {
        let cluster = IsolatedPostgres::start().await?;
        let database = cluster.create_database().await?;
        let mut db = database.connect().await?;
        edda_runtime::migrate(&mut db).await?;
        let resource = resources::ResourceFixture::install(&mut db).await?;
        Ok(Self {
            db,
            database,
            cluster,
            resource,
        })
    }
    async fn guard(&mut self, ttl: u32, overall: u32) -> Result<AcquisitionReservation> {
        observe_resources(&mut self.db).await?;
        begin_renewable_acquisition(
            &mut self.db,
            &self
                .resource
                .policy
                .source_root
                .join(uuid::Uuid::new_v4().to_string()),
            &self
                .resource
                .policy
                .staging_root
                .join(uuid::Uuid::new_v4().to_string()),
            1048576,
            ttl,
            overall,
        )
        .await
    }
    async fn row(&mut self, id: uuid::Uuid) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT pg_catalog.to_jsonb(r) FROM edda_ingestion.resource_reservation r WHERE id=$1::text::uuid").bind(id.to_string()).fetch_one(&mut self.db).await?)
    }
    async fn release_all(&mut self) -> Result<()> {
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id::text FROM edda_ingestion.resource_reservation")
                .fetch_all(&mut self.db)
                .await?;
        for id in ids {
            release_resources(&mut self.db, id.parse()?).await?;
        }
        ensure!(observe_resources(&mut self.db).await?["allowed"] == true);
        Ok(())
    }
}
#[tokio::test]
#[ignore = "owned isolated renewal CAS, actual expiry/late acknowledgement, terminal cancellation and retained commitments"]
async fn renewable_lease_never_resurrects_after_stale_cas_expiry_or_late_ack() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(25),async {
        let mut f=Fixture::new().await?;let guard=f.guard(2,8).await?;let id=guard.id();
        let receipt=renew_acquisition(&mut f.db,&guard).await?;ensure!(receipt["renewal_fence"]==1);
        let before=f.row(id).await?;
        observe_resources(&mut f.db).await?;
        let stale:Value=sqlx::query_scalar("SELECT edda_ingestion.renew_resources($1::text::uuid,0,$2)").bind(id.to_string()).bind(guard.policy_revision()).fetch_one(&mut f.db).await?;
        ensure!(stale["allowed"]==false&&stale["reason"]=="resource_renewal_fence_changed");ensure!(f.row(id).await?==before);
        guard.cancel();ensure!(renew_acquisition(&mut f.db,&guard).await.is_err());ensure!(guard.check_live().is_err());ensure!(f.row(id).await?==before);
        f.release_all().await?;
        let guard=f.guard(1,4).await?;let id=guard.id();tokio::time::sleep(Duration::from_millis(1100)).await;
        ensure!(renew_acquisition(&mut f.db,&guard).await.is_err());ensure!(guard.check_live().is_err());
        let before=f.row(id).await?;observe_resources(&mut f.db).await?;
        let expired:Value=sqlx::query_scalar("SELECT edda_ingestion.renew_resources($1::text::uuid,0,$2)").bind(id.to_string()).bind(guard.policy_revision()).fetch_one(&mut f.db).await?;
        ensure!(expired["reason"]=="resource_renewal_expired"&&f.row(id).await?==before);f.release_all().await?;
        // This fixture trigger delays only the renewal acknowledgement. The
        // SQL extension succeeds while the old local lease expires; local work
        // must remain terminal despite a still-live extended server row.
        let guard=f.guard(2,8).await?;let id=guard.id();
        sqlx::raw_sql("CREATE FUNCTION edda_ingestion.test_delay_renewal_ack() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(1.1);RETURN NEW;END $$;CREATE TRIGGER test_delay_renewal_ack AFTER UPDATE ON edda_ingestion.resource_reservation FOR EACH ROW WHEN(NEW.renewal_fence>OLD.renewal_fence) EXECUTE FUNCTION edda_ingestion.test_delay_renewal_ack()").execute(&mut f.db).await?;
        tokio::time::sleep(Duration::from_millis(1100)).await;
        ensure!(renew_acquisition(&mut f.db,&guard).await.is_err(),"late renewal acknowledgement revived an expired local lease");ensure!(guard.check_live().is_err());
        let live:bool=sqlx::query_scalar("SELECT expires_at>clock_timestamp() AND renewal_fence=1 FROM edda_ingestion.resource_reservation WHERE id=$1::text::uuid").bind(id.to_string()).fetch_one(&mut f.db).await?;ensure!(live,"fixture did not preserve a successful server extension after late ACK");
        ensure!(renew_acquisition(&mut f.db,&guard).await.is_err());ensure!(f.row(id).await?["renewal_fence"]==1);
        f.cluster.assert_storage_bound()?;Ok::<_,anyhow::Error>(())
    }).await??;
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated renewable reservation rejects stale observations, pressure, failed measurement, policy drift and legacy/unknown tokens"]
async fn renewable_commitment_requires_fresh_same_policy_measured_headroom() -> Result<()> {
    let mut f = Fixture::new().await?;
    let guard = f.guard(5, 20).await?;
    let id = guard.id();
    let stale: Value =
        sqlx::query_scalar("SELECT edda_ingestion.renew_resources($1::text::uuid,0,$2)")
            .bind(id.to_string())
            .bind(guard.policy_revision())
            .fetch_one(&mut f.db)
            .await?;
    ensure!(stale["reason"] == "resource_renewal_requires_new_observation");
    release_resources(&mut f.db, id).await?;
    ensure!(renew_acquisition(&mut f.db, &guard).await.is_err());
    ensure!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_ingestion.resource_reservation")
            .fetch_one(&mut f.db)
            .await?
            == 0
    );
    observe_resources(&mut f.db).await?;
    let legacy = begin_acquisition(
        &mut f.db,
        &f.resource.policy.source_root.join("legacy"),
        &f.resource.policy.staging_root.join("legacy"),
        1048576,
        5,
    )
    .await?;
    let refused: Value =
        sqlx::query_scalar("SELECT edda_ingestion.renew_resources($1::text::uuid,0,$2)")
            .bind(legacy.id().to_string())
            .bind(legacy.policy_revision())
            .fetch_one(&mut f.db)
            .await?;
    ensure!(refused["reason"] == "resource_renewal_unknown");
    f.release_all().await?;
    let guard = f.guard(5, 20).await?;
    let before = f.row(guard.id()).await?;
    std::os::unix::fs::symlink(
        &f.resource.policy.source_root,
        f.resource.policy.staging_root.join("unmeasured-link"),
    )?;
    ensure!(renew_acquisition(&mut f.db, &guard).await.is_err() && guard.check_live().is_err());
    ensure!(f.row(guard.id()).await? == before);
    let valid: bool =
        sqlx::query_scalar("SELECT valid FROM edda_ingestion.resource_observation WHERE singleton")
            .fetch_one(&mut f.db)
            .await?;
    ensure!(
        !valid,
        "failed renewal measurement restored an older valid observation"
    );
    fs::remove_file(f.resource.policy.staging_root.join("unmeasured-link"))?;
    f.release_all().await?;
    let mut policy = f.resource.policy.clone();
    policy.max_staging_bytes = 4 * 1048576;
    configure_resource_policy(&mut f.db, &policy).await?;
    let guard = f.guard(5, 20).await?;
    fs::write(
        policy.staging_root.join("pressure.bin"),
        vec![0u8; 4 * 1048576],
    )?;
    let before = f.row(guard.id()).await?;
    ensure!(renew_acquisition(&mut f.db, &guard).await.is_err() && guard.check_live().is_err());
    ensure!(f.row(guard.id()).await? == before);
    fs::remove_file(policy.staging_root.join("pressure.bin"))?;
    f.release_all().await?;
    let guard = f.guard(5, 20).await?;
    let before = f.row(guard.id()).await?;
    sqlx::query("UPDATE edda_ingestion.resource_policy SET revision=revision+1 WHERE singleton")
        .execute(&mut f.db)
        .await?;
    ensure!(renew_acquisition(&mut f.db, &guard).await.is_err());
    ensure!(f.row(guard.id()).await? == before);
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated renewable operator ports preserve strict bounds, reject SQLx/raw outer transactions before observation, and deny real runtime roles"]
async fn renewal_requires_idle_operator_and_cannot_broaden_its_capability_or_bounds() -> Result<()>
{
    let mut f = Fixture::new().await?;
    let guard = f.guard(5, 20).await?;
    let before = f.row(guard.id()).await?;
    for sql in [
        "UPDATE edda_ingestion.resource_reservation SET renewal_policy_revision=NULL",
        "UPDATE edda_ingestion.resource_reservation SET overall_deadline=NULL",
        "UPDATE edda_ingestion.resource_reservation SET renewal_ttl_seconds=301",
        "UPDATE edda_ingestion.resource_reservation SET overall_deadline=created_at+interval '86401 seconds'",
        "UPDATE edda_ingestion.resource_reservation SET source_bytes=67108865",
    ] {
        ensure!(
            sqlx::query(sql).execute(&mut f.db).await.is_err(),
            "renewable metadata accepted partial or larger-than-existing bounds"
        );
        ensure!(f.row(guard.id()).await? == before);
    }
    let mut tx = f.db.begin().await?;
    ensure!(renew_acquisition(&mut tx, &guard).await.is_err());
    tx.rollback().await?;
    ensure!(guard.check_live().is_err() && f.row(guard.id()).await? == before);
    f.release_all().await?;
    let guard = f.guard(5, 20).await?;
    let before = f.row(guard.id()).await?;
    sqlx::query("BEGIN").execute(&mut f.db).await?;
    ensure!(
        renew_acquisition(&mut f.db, &guard).await.is_err(),
        "literal BEGIN bypassed independent observation commit ownership"
    );
    sqlx::query("ROLLBACK").execute(&mut f.db).await?;
    ensure!(guard.check_live().is_err() && f.row(guard.id()).await? == before);
    ensure!(
        sqlx::query_scalar::<_, bool>(
            "SELECT valid FROM edda_ingestion.resource_observation WHERE singleton"
        )
        .fetch_one(&mut f.db)
        .await?,
        "refused nested renewal changed physical observation"
    );
    f.release_all().await?;
    sqlx::query("BEGIN").execute(&mut f.db).await?;
    let result = begin_renewable_acquisition(
        &mut f.db,
        &f.resource.policy.source_root.join("nested-new"),
        &f.resource.policy.staging_root.join("nested-new"),
        1048576,
        5,
        20,
    )
    .await;
    ensure!(result.is_err());
    sqlx::query("ROLLBACK").execute(&mut f.db).await?;
    ensure!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_ingestion.resource_reservation")
            .fetch_one(&mut f.db)
            .await?
            == 0
    );
    let roles = edda_runtime::RoleSet::with_prefix(f.database.name());
    edda_runtime::configure_roles(&mut f.db, &roles).await?;
    for capability in ["cache", "importer", "reader"] {
        let login = format!("{}_renew_{capability}", f.database.name());
        edda_runtime::authorize_login(&mut f.db, &login, capability).await?;
        let mut service =
            PgConnection::connect_with(&f.database.options().username(&login)).await?;
        for statement in [
            "SELECT edda_ingestion.reserve_renewable_resources(1,1,2,1)",
            "SELECT edda_ingestion.renew_resources('00000000-0000-0000-0000-000000000000'::uuid,0,1)",
            "SELECT overall_deadline FROM edda_ingestion.resource_reservation",
        ] {
            ensure!(
                sqlx::query(statement).execute(&mut service).await.is_err(),
                "scoped runtime obtained operator renewal capability or private deadline data"
            );
        }
    }
    f.cluster.assert_storage_bound()?;
    Ok(())
}

fn scan(
    f: &Fixture,
    input: &Path,
    sha: &str,
    output: &Path,
    stage: &Path,
    overall: Option<u32>,
) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_edda-broad-scan"));
    command
        .env_clear()
        .env("PGHOST", f.cluster.socket_dir())
        .env("PGPORT", "55432")
        .env("PGUSER", f.database.options().get_username())
        .env("PGPASSFILE", "/dev/null")
        .args([
            "--database",
            f.database.name(),
            "run",
            "--resource-seconds",
            "2",
            "--resource-bytes",
            "4194304",
        ])
        .args(["--chunk-records", "1", "--input"])
        .arg(input)
        .args(["--artifact-sha256", sha, "--output-dir"])
        .arg(output)
        .arg("--resource-staging-dir")
        .arg(stage)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(overall) = overall {
        command
            .arg("--overall-resource-seconds")
            .arg(overall.to_string());
    }
    command
}
async fn source(f: &mut Fixture) -> Result<(PathBuf, String)> {
    edda_cache::configure(&mut f.db, &cache_fixture::policy(), None).await?;
    edda_cache::update_interest(
        &mut f.db,
        &CoarseInterest {
            schema_version: 1,
            commander_id: CommanderId::new("synthetic")?,
            source_generation: "b".repeat(64),
            source_revision: 1,
            confirmed_position: Some(PositionLy {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            }),
            observed_at: Some("2000-01-01T00:00:00Z".into()),
            received_at_unix: Some(946684800),
            transport_gap: false,
        },
    )
    .await?;
    let rows=(1..=12).map(|id|json!({"id64":id,"name":format!("Synthetic {id}"),"coords":{"x":id,"y":0,"z":0},"bodies":[]})).collect::<Vec<_>>();
    let raw = serde_json::to_vec(&rows)?;
    let input = f.resource.policy.source_root.join("source.json");
    fs::write(&input, &raw)?;
    // Delays are fixture-only and recorded, never a production pacing option.
    // Fence equality across each actual transaction and separate transaction IDs
    // establish sequential renewal/commit ownership without wall-clock spoofing.
    sqlx::raw_sql("CREATE TABLE edda_ingestion.test_phase(kind text,tx bigint,fence bigint);CREATE FUNCTION edda_ingestion.test_chunk_phase() RETURNS trigger LANGUAGE plpgsql AS $$ DECLARE before_fence bigint;after_fence bigint;BEGIN SELECT renewal_fence INTO before_fence FROM edda_ingestion.resource_reservation WHERE id=NEW.execution_token;PERFORM pg_sleep(0.35);SELECT renewal_fence INTO after_fence FROM edda_ingestion.resource_reservation WHERE id=NEW.execution_token;IF before_fence IS DISTINCT FROM after_fence THEN RAISE EXCEPTION 'renewal overlapped a chunk commit';END IF;INSERT INTO edda_ingestion.test_phase VALUES('chunk',txid_current(),after_fence);RETURN NEW;END $$;CREATE TRIGGER test_chunk_phase BEFORE UPDATE ON edda_ingestion.broad_scan_run FOR EACH ROW WHEN(NEW.committed_records>OLD.committed_records) EXECUTE FUNCTION edda_ingestion.test_chunk_phase();CREATE FUNCTION edda_ingestion.test_renewal_phase() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO edda_ingestion.test_phase VALUES('renew',txid_current(),NEW.renewal_fence);RETURN NEW;END $$;CREATE TRIGGER test_renewal_phase AFTER UPDATE ON edda_ingestion.resource_reservation FOR EACH ROW WHEN(NEW.renewal_fence>OLD.renewal_fence) EXECUTE FUNCTION edda_ingestion.test_renewal_phase()").execute(&mut f.db).await?;
    observe_resources(&mut f.db).await?;
    Ok((input, format!("{:x}", Sha256::digest(raw))))
}
#[tokio::test]
#[ignore = "owned actual BroadScan process renews2sTTL across fixture-controlled >4s preparation without changing frozen source/selection/caps"]
async fn broad_process_renews_between_chunks_and_overall_deadline_stays_absolute() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(25),async {
        for (overall,success) in [(Some(10),true),(Some(3),false),(None,false)] {
            let mut f=Fixture::new().await?;let (input,sha)=source(&mut f).await?;
            let output=f.resource.policy.source_root.join("report");let stage=f.resource.policy.staging_root.join("stage");let started=Instant::now();
            let child=scan(&f,&input,&sha,&output,&stage,overall).output().await?;
            ensure!(child.stdout.len()<65536&&child.stderr.len()<65536);ensure!(child.status.success()==success,"unexpected short-TTL BroadScan outcome: {}",String::from_utf8_lossy(&child.stderr));
            let row=sqlx::query("SELECT id::text,frozen_plan,plan_sha256,committed_records,state,execution_token::text FROM edda_ingestion.broad_scan_run").fetch_one(&mut f.db).await?;
            let renewals:i64=sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.test_phase WHERE kind='renew'").fetch_one(&mut f.db).await?;ensure!(if overall.is_some(){renewals>=1}else{renewals==0},"process renewal did not match explicit opt-in");
            let overlap:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_ingestion.test_phase a JOIN edda_ingestion.test_phase b USING(tx) WHERE a.kind<>b.kind)").fetch_one(&mut f.db).await?;ensure!(!overlap);
            let records:i64=row.get("committed_records");let systems:i64=sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog").fetch_one(&mut f.db).await?;ensure!(records==systems);
            if success {ensure!(records==12&&started.elapsed()>Duration::from_secs(4)&&output.is_dir());ensure!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM edda_ingestion.resource_reservation").fetch_one(&mut f.db).await?==0);}else{ensure!(records<12&&records>0&&!output.exists());ensure!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM edda_ingestion.resource_reservation").fetch_one(&mut f.db).await?==1);}
            ensure!(!stage.exists());ensure!(format!("{:x}",Sha256::digest(fs::read(&input)?))==sha);
            f.cluster.assert_storage_bound()?;
        }Ok::<_,anyhow::Error>(())
    }).await??;
    Ok(())
}

#[tokio::test]
#[ignore = "owned actual BroadScan pressure after renewal stops publication, retains token and resumes with exact frozen plan after explicit review"]
async fn broad_process_pressure_after_renewal_retains_partial_progress_and_resumes_from_zero()
-> Result<()> {
    tokio::time::timeout(Duration::from_secs(25),async {
        let mut f=Fixture::new().await?;
        let mut policy=f.resource.policy.clone();policy.max_staging_bytes=8*1048576;configure_resource_policy(&mut f.db,&policy).await?;
        let (input,sha)=source(&mut f).await?;let output=policy.source_root.join("report");let stage=policy.staging_root.join("stage");
        let mut child=scan(&f,&input,&sha,&output,&stage,Some(10)).spawn()?;
        let (run,plan,before)=tokio::time::timeout(Duration::from_secs(6),async {
            loop {
                ensure!(child.try_wait()?.is_none(),"owned scan ended before pressure boundary");
                if let Some(row)=sqlx::query_as::<_,(String,String,i64)>("SELECT b.id::text,b.plan_sha256,b.committed_records FROM edda_ingestion.broad_scan_run b JOIN edda_ingestion.resource_reservation r ON r.id=b.execution_token WHERE r.renewal_fence>=1 AND b.committed_records>=3").fetch_optional(&mut f.db).await? {break Ok::<_,anyhow::Error>(row);}
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await??;
        // This is an owned real file, not a forged SQL observation. A current
        // bounded transaction may finish; the next measured phase must refuse.
        fs::write(policy.staging_root.join("pressure.bin"),vec![0u8;9*1048576])?;
        let failed=child.wait_with_output().await?;ensure!(!failed.status.success());ensure!(failed.stdout.len()<65536&&failed.stderr.len()<65536);
        let state=broad::read(&mut f.db,run.parse()?).await?;
        ensure!(state.state=="failed"&&state.progress.committed_records>=before as u64&&state.progress.committed_records<=before as u64+1&&state.progress.committed_records<12);
        ensure!(state.plan_sha256==plan&&!output.exists()&&!stage.exists());
        ensure!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM edda_ingestion.resource_reservation").fetch_one(&mut f.db).await?==1);
        fs::remove_file(policy.staging_root.join("pressure.bin"))?;f.release_all().await?;
        // Change live private interest only after the failed execution. Resume
        // must replay/verify the saved prefix under the original frozen plan.
        edda_cache::update_interest(&mut f.db,&CoarseInterest{schema_version:1,commander_id:CommanderId::new("synthetic")?,source_generation:"b".repeat(64),source_revision:2,confirmed_position:Some(PositionLy{x:9000.0,y:0.0,z:0.0}),observed_at:None,received_at_unix:Some(100),transport_gap:false}).await?;
        let mut resumed=scan(&f,&input,&sha,&output,&stage,Some(10));resumed.arg("--resume-run").arg(&run);
        let done=resumed.output().await?;ensure!(done.status.success(),"owned scan failed explicit same-plan resume: {}",String::from_utf8_lossy(&done.stderr));
        let done=broad::read(&mut f.db,run.parse()?).await?;
        ensure!(done.state=="complete"&&done.progress.committed_records==12&&done.plan_sha256==plan&&serde_json::to_value(&done.plan)?==serde_json::to_value(&state.plan)?);
        ensure!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM edda_catalog.system_catalog").fetch_one(&mut f.db).await?==12,"zero replay duplicated public identities");
        ensure!(format!("{:x}",Sha256::digest(fs::read(&input)?))==sha&&output.is_dir()&&!stage.exists());
        f.cluster.assert_storage_bound()?;Ok::<_,anyhow::Error>(())
    }).await??;
    Ok(())
}
