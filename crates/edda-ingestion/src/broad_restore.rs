//! Explicit offline snapshot/recovery of private Broad progress. No file access,
//! reservations, scan execution, schema migration or service grants occur here.
use crate::broad::{self, Run};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub version: u32,
    pub present: bool,
    pub runs: u32,
    pub running: u32,
    pub failed: u32,
    pub complete: u32,
    pub sha256: String,
}
impl Snapshot {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && self.runs <= 128
                && self
                    .running
                    .checked_add(self.failed)
                    .and_then(|n| n.checked_add(self.complete))
                    == Some(self.runs)
                && (self.present || self.runs == 0)
                && self.sha256.len() == 64
                && self
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "invalid bounded Broad snapshot report"
        );
        Ok(())
    }
}
async fn scope(db: &mut PgConnection) -> Result<sqlx::Transaction<'_, sqlx::Postgres>> {
    let mut tx = db.begin().await?;
    let result=async {
        sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL timezone='UTC'").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL statement_timeout='5s'").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL lock_timeout='2s'").execute(&mut *tx).await?;
        let allowed:bool=sqlx::query_scalar("SELECT pg_catalog.bool_and(r.rolsuper OR pg_catalog.pg_has_role(r.oid,'pg_database_owner','MEMBER')) FROM pg_catalog.pg_roles r WHERE r.rolname IN (current_user,session_user)").fetch_one(&mut *tx).await?;
        ensure!(allowed,"Broad backup/review requires current and session database operator authority");
        crate::lock(&mut tx).await?;
        Ok::<_,anyhow::Error>(())
    }.await;
    if let Err(error) = result {
        tx.rollback().await?;
        return Err(error);
    }
    Ok(tx)
}
async fn inventory(db: &mut PgConnection) -> Result<Option<Vec<String>>> {
    let present: bool = sqlx::query_scalar(
        "SELECT pg_catalog.to_regclass('edda_ingestion.broad_scan_run') IS NOT NULL",
    )
    .fetch_one(&mut *db)
    .await?;
    if !present {
        return Ok(None);
    }
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id::pg_catalog.text FROM edda_ingestion.broad_scan_run ORDER BY id LIMIT 129",
    )
    .fetch_all(&mut *db)
    .await?;
    ensure!(
        ids.len() <= 128,
        "Broad backup inventory exceeds bounded history capacity"
    );
    if !ids.is_empty() {
        let supported:bool=sqlx::query_scalar("SELECT count(*)=2 FROM pg_catalog.pg_attribute WHERE attrelid='edda_ingestion.broad_scan_run'::pg_catalog.regclass AND NOT attisdropped AND attname IN ('restore_review_required','resume_resource_policy_revision')").fetch_one(db).await?;
        ensure!(
            supported,
            "nonempty Broad backup requires explicit migration26 restore support"
        );
    }
    Ok(Some(ids))
}
fn validate_run(run: &Run, eof: bool, source_bytes: Option<i64>) -> Result<()> {
    let p = &run.progress;
    let limits = &run.plan.limits;
    ensure!(
        run.fence > 0
            && run.resume_resource_policy_revision.is_none_or(|v| v > 0)
            && (!run.restore_review_required
                || (run.state == "failed" && run.resume_resource_policy_revision.is_none()))
            && p.committed_records <= limits.max_records
            && p.committed_chunks <= p.committed_records
            && p.admitted_systems <= limits.max_detail_systems
            && p.admitted_bodies <= limits.max_detail_bodies
            && p.admitted_bytes <= limits.max_detail_bytes
            && p.admitted_systems
                .checked_add(p.deferred_systems)
                .is_some_and(|n| n <= p.committed_records)
            && p.prefix_sha256.len() == 64
            && p.prefix_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "Broad snapshot progress exceeds its frozen plan"
    );
    ensure!(
        match run.state.as_str() {
            "complete" =>
                eof && source_bytes.is_some_and(|n| n >= 0 && (n as u64) <= limits.max_input_bytes),
            "running" | "failed" => !eof && source_bytes.is_none(),
            _ => false,
        },
        "Broad snapshot EOF/state metadata differs"
    );
    Ok(())
}
async fn snapshot_inner(db: &mut PgConnection) -> Result<Snapshot> {
    let ids = inventory(db).await?;
    let mut hash = Sha256::new();
    hash.update(b"edda-broad-backup-v1\0");
    let mut result = Snapshot {
        version: 1,
        present: ids.is_some(),
        runs: 0,
        running: 0,
        failed: 0,
        complete: 0,
        sha256: String::new(),
    };
    for id in ids.into_iter().flatten() {
        let run = broad::read(db, id.parse()?)
            .await
            .context("invalid Broad backup frozen state")?;
        // One bounded plan/row at a time; never aggregate private plans into JSON.
        let row=sqlx::query("SELECT verified_eof,source_bytes,pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(pg_catalog.to_jsonb(r)::pg_catalog.text,'UTF8')),'hex') AS hash FROM edda_ingestion.broad_scan_run r WHERE id=$1::pg_catalog.text::pg_catalog.uuid").bind(&id).fetch_one(&mut *db).await?;
        validate_run(&run, row.get("verified_eof"), row.get("source_bytes"))?;
        hash.update(row.get::<String, _>("hash").as_bytes());
        result.runs += 1;
        match run.state.as_str() {
            "running" => result.running += 1,
            "failed" => result.failed += 1,
            "complete" => result.complete += 1,
            _ => unreachable!(),
        }
    }
    hash.update(result.runs.to_be_bytes());
    result.sha256 = format!("{:x}", hash.finalize());
    result.validate()?;
    Ok(result)
}
pub async fn snapshot(db: &mut PgConnection) -> Result<Snapshot> {
    let mut tx = scope(db).await?;
    let result = tokio::time::timeout(Duration::from_secs(10), snapshot_inner(&mut tx))
        .await
        .context("bounded Broad backup snapshot timed out")
        .and_then(|v| v);
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}
/// Restored targets stay inactive. Completed EOF history is byte-for-byte
/// untouched; unfinished work loses its old execution identity and requires review.
pub async fn quiesce(db: &mut PgConnection) -> Result<Value> {
    let mut tx = scope(db).await?;
    let result=tokio::time::timeout(Duration::from_secs(10),async {
        let before=snapshot_inner(&mut tx).await?;
        let reservations:i64=sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.resource_reservation").fetch_one(&mut *tx).await?;
        ensure!(reservations==0,"Broad restore refuses outstanding acquisition commitments");
        let changed=if before.runs>0 {
            sqlx::query("UPDATE edda_ingestion.broad_scan_run SET fence=fence+1,execution_token=pg_catalog.gen_random_uuid(),state='failed',reason='restored_host_review',restore_review_required=true,resume_resource_policy_revision=NULL,updated_at=pg_catalog.clock_timestamp() WHERE state<>'complete'").execute(&mut *tx).await?.rows_affected()
        }else{0};
        Ok::<Value,anyhow::Error>(json!({"status":"restored_broad_quiesced","runs":before.runs,"completed_history_preserved":before.complete,"unfinished_runs_require_review":changed,"started":false,"reserved_resources":false,"frozen_plan_changed":false}))
    }).await.context("bounded Broad restore quiescence timed out").and_then(|v|v);
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}
/// Explicit operator acknowledgement of the target's freshly attested resource
/// policy. Original plan/selection/limits/hash and committed prefix remain fixed.
pub async fn review_restored(
    db: &mut PgConnection,
    id: Uuid,
    expected_fence: i64,
    expected_plan_sha256: &str,
) -> Result<Value> {
    ensure!(
        expected_fence > 0
            && expected_fence < i64::MAX
            && expected_plan_sha256.len() == 64
            && expected_plan_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "invalid Broad restore-review compare-and-swap"
    );
    let mut tx = scope(db).await?;
    let result=tokio::time::timeout(Duration::from_secs(10),async {
        let run=broad::read(&mut tx,id).await?;
        ensure!(run.restore_review_required && run.state=="failed" && run.fence==expected_fence && run.plan_sha256==expected_plan_sha256,"Broad restore marker/fence/plan compare-and-swap differs");
        let held:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_ingestion.resource_reservation WHERE id=$1::pg_catalog.text::pg_catalog.uuid)").bind(run.execution_token.to_string()).fetch_one(&mut *tx).await?;
        ensure!(!held,"Broad restore review refuses an outstanding execution commitment");
        let admission=crate::resource_admission(&mut tx,0,0,0).await?;
        ensure!(admission["allowed"]==true,"Broad restore review requires fresh target-host resource admission");
        let revision:i64=sqlx::query_scalar("SELECT revision FROM edda_ingestion.resource_policy WHERE singleton").fetch_one(&mut *tx).await?;
        let changed=sqlx::query("UPDATE edda_ingestion.broad_scan_run SET restore_review_required=false,resume_resource_policy_revision=$4,fence=fence+1,execution_token=pg_catalog.gen_random_uuid(),reason='restored_resource_reviewed',updated_at=pg_catalog.clock_timestamp() WHERE id=$1::pg_catalog.text::pg_catalog.uuid AND fence=$2 AND plan_sha256=$3 AND restore_review_required AND state='failed'").bind(id.to_string()).bind(expected_fence).bind(expected_plan_sha256).bind(revision).execute(&mut *tx).await?.rows_affected();
        ensure!(changed==1,"Broad restore review lost its compare-and-swap");
        Ok::<Value,anyhow::Error>(json!({"status":"restored_broad_reviewed","run_id":id,"fence":expected_fence+1,"resource_policy_revision":revision,"original_resource_policy_revision":run.plan.resource_policy_revision,"plan_sha256":run.plan_sha256,"frozen_plan_changed":false,"started":false,"reserved_resources":false,"source_reverification_required":true}))
    }).await.context("bounded Broad restore review timed out").and_then(|v|v);
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}
