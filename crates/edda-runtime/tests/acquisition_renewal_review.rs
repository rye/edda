//! Independent operator renewal, cancellation, resource and backup boundaries.
#![cfg(unix)]
#[path = "../../edda-private-journal/tests/support/mod.rs"]
mod private;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Result, ensure};
use edda_ingestion::{
    AcquisitionReservation, begin_renewable_acquisition, observe_resources, release_resources,
    renew_acquisition,
};
use edda_runtime::{
    RoleSet,
    backup::{BackupLimits, BackupOptions, LocalTools, backup},
};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{fs, os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
struct Fixture {
    cluster: IsolatedPostgres,
    database: IsolatedDatabase,
    db: PgConnection,
    resources: resources::ResourceFixture,
    roles: RoleSet,
}
impl Fixture {
    async fn new() -> Result<Self> {
        let cluster = IsolatedPostgres::start().await?;
        let database = cluster.create_database().await?;
        let mut db = database.connect().await?;
        edda_runtime::migrate(&mut db).await?;
        let roles = RoleSet::with_prefix(database.name());
        edda_runtime::configure_roles(&mut db, &roles).await?;
        let resources = resources::ResourceFixture::install(&mut db).await?;
        Ok(Self {
            cluster,
            database,
            db,
            resources,
            roles,
        })
    }
    async fn guard(&mut self, ttl: u32, overall: u32) -> Result<AcquisitionReservation> {
        observe_resources(&mut self.db).await?;
        begin_renewable_acquisition(
            &mut self.db,
            &self
                .resources
                .policy
                .source_root
                .join(uuid::Uuid::new_v4().to_string()),
            &self
                .resources
                .policy
                .staging_root
                .join(uuid::Uuid::new_v4().to_string()),
            1024,
            ttl,
            overall,
        )
        .await
    }
    async fn state(&mut self) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('reservations',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(r) ORDER BY id) FROM edda_ingestion.resource_reservation r),'observation',(SELECT pg_catalog.to_jsonb(o) FROM edda_ingestion.resource_observation o))").fetch_one(&mut self.db).await?)
    }
    async fn row(&mut self, id: uuid::Uuid) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT pg_catalog.to_jsonb(r) FROM edda_ingestion.resource_reservation r WHERE id=$1::pg_catalog.text::pg_catalog.uuid").bind(id.to_string()).fetch_one(&mut self.db).await?)
    }
    async fn release(&mut self, id: uuid::Uuid) -> Result<()> {
        release_resources(&mut self.db, id).await?;
        observe_resources(&mut self.db).await?;
        Ok(())
    }
}
#[tokio::test]
#[ignore = "explicit isolated blocked pg_locks probe retains the ingestion-owned one-second deadline"]
async fn blocked_idle_probe_times_out_before_observation_or_reservation_mutation() -> Result<()> {
    let mut f = Fixture::new().await?;
    let guard = f.guard(10, 30).await?;
    // The owner probe must remain bounded even when this operator connection
    // has no caller-selected statement or lock timeout.
    sqlx::raw_sql("SET statement_timeout=0;SET lock_timeout=0")
        .execute(&mut f.db)
        .await?;
    let before = f.state().await?;
    let source = f.resources.policy.source_root.join("blocked-probe-source");
    let staging = f
        .resources
        .policy
        .staging_root
        .join("blocked-probe-staging");
    let mut blocker = f.database.connect().await?;
    let mut lock = blocker.begin().await?;
    sqlx::query("LOCK TABLE pg_catalog.pg_locks IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await?;
    let started = std::time::Instant::now();
    let begin = tokio::time::timeout(
        Duration::from_secs(3),
        begin_renewable_acquisition(&mut f.db, &source, &staging, 1024, 10, 30),
    )
    .await;
    let elapsed = started.elapsed();
    lock.rollback().await?;
    f.db.ping().await?;
    let begin =
        begin.map_err(|_| anyhow::anyhow!("renewable begin exceeded its idle-probe deadline"))?;
    ensure!(
        begin.is_err() && elapsed >= Duration::from_millis(900) && elapsed < Duration::from_secs(2),
        "renewable begin did not refuse its blocked idle probe near one second: {elapsed:?}"
    );
    ensure!(
        f.state().await? == before,
        "blocked begin mutated resource state"
    );

    let mut lock = blocker.begin().await?;
    sqlx::query("LOCK TABLE pg_catalog.pg_locks IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await?;
    let started = std::time::Instant::now();
    let renew =
        tokio::time::timeout(Duration::from_secs(3), renew_acquisition(&mut f.db, &guard)).await;
    let elapsed = started.elapsed();
    lock.rollback().await?;
    f.db.ping().await?;
    let renew = renew.map_err(|_| anyhow::anyhow!("renewal exceeded its idle-probe deadline"))?;
    ensure!(
        renew.is_err() && elapsed >= Duration::from_millis(900) && elapsed < Duration::from_secs(2),
        "renewal did not refuse its blocked idle probe near one second"
    );
    ensure!(
        guard.check_live().is_err(),
        "timed-out renewal left its local producer live"
    );
    ensure!(
        f.state().await? == before,
        "blocked renewal mutated resource state"
    );
    blocker.close().await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}
#[tokio::test]
#[ignore = "explicit isolated direct SQL renewal requires both operator identities even through a definer"]
async fn sql_ports_refuse_downscoped_current_and_untrusted_session_before_mutation() -> Result<()> {
    let mut f = Fixture::new().await?;
    let guard = f.guard(5, 20).await?;
    let owner_ok:bool=sqlx::query_scalar("SELECT pg_catalog.bool_and(pg_catalog.pg_get_userbyid(p.proowner)=$1 AND NOT p.prosecdef AND NOT pg_catalog.has_function_privilege('public',p.oid,'EXECUTE')) FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname='edda_ingestion' AND p.proname IN ('reserve_renewable_resources','renew_resources')").bind(&f.roles.ingestion_owner).fetch_one(&mut f.db).await?;
    ensure!(owner_ok, "renewal ports lack closed invoker ownership");
    let before = f.state().await?;
    sqlx::query(&format!("SET ROLE {}", f.roles.ingestion_owner))
        .execute(&mut f.db)
        .await?;
    let reserve = sqlx::query("SELECT edda_ingestion.reserve_renewable_resources(1,5,20,1)")
        .execute(&mut f.db)
        .await;
    let renew = sqlx::query(
        "SELECT edda_ingestion.renew_resources($1::pg_catalog.text::pg_catalog.uuid,0,$2)",
    )
    .bind(guard.id().to_string())
    .bind(guard.policy_revision())
    .execute(&mut f.db)
    .await;
    sqlx::query("RESET ROLE").execute(&mut f.db).await?;
    ensure!(
        reserve.is_err() && renew.is_err(),
        "operator session bypassed nonoperator current caller"
    );
    ensure!(f.state().await? == before);
    let login = format!("{}_renew_review", f.database.name());
    sqlx::raw_sql(&format!("CREATE ROLE {login} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;CREATE SCHEMA renewal_review;CREATE FUNCTION renewal_review.reserve() RETURNS boolean LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$ SELECT (edda_ingestion.reserve_renewable_resources(1,5,20,1)->>'allowed')::boolean $$;REVOKE ALL ON FUNCTION renewal_review.reserve() FROM PUBLIC;GRANT USAGE ON SCHEMA renewal_review TO {login};GRANT EXECUTE ON FUNCTION renewal_review.reserve() TO {login}")).execute(&mut f.db).await?;
    let mut service = PgConnection::connect_with(&f.database.options().username(&login)).await?;
    ensure!(
        sqlx::query("SELECT renewal_review.reserve()")
            .execute(&mut service)
            .await
            .is_err(),
        "operator definer current caller bypassed untrusted session"
    );
    ensure!(f.state().await? == before);
    ensure!(
        sqlx::query_scalar::<_, bool>("SELECT renewal_review.reserve()")
            .fetch_one(&mut f.db)
            .await?,
        "normal operator control failed"
    );
    service.close().await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}
#[tokio::test]
#[ignore = "explicit isolated cancelled renewal future terminalizes all Arc guards and retains SQL commitment"]
async fn abandoned_renewal_terminalizes_clones_without_releasing_or_recreating_token() -> Result<()>
{
    let mut f = Fixture::new().await?;
    let guard = Arc::new(f.guard(5, 20).await?);
    let clone = guard.clone();
    let id = guard.id();
    let before = f.state().await?;
    let mut blocker = f.database.connect().await?;
    sqlx::query("SELECT pg_catalog.pg_advisory_lock(734781940::pg_catalog.int8)")
        .execute(&mut blocker)
        .await?;
    let result = tokio::time::timeout(
        Duration::from_millis(40),
        renew_acquisition(&mut f.db, &guard),
    )
    .await;
    ensure!(result.is_err(), "fixture did not abandon blocked renewal");
    ensure!(
        guard.check_live().is_err() && clone.check_progress(0, 0).is_err(),
        "dropped renewal future left cloned local work live"
    );
    sqlx::query("SELECT pg_catalog.pg_advisory_unlock(734781940::pg_catalog.int8)")
        .execute(&mut blocker)
        .await?;
    blocker.close().await?;
    ensure!(
        f.state().await? == before,
        "abandoned renewal committed observation or token changes"
    );
    drop(guard);
    drop(clone);
    ensure!(
        f.row(id).await?["renewal_fence"] == 0,
        "dropping producers released or recreated the commitment"
    );
    f.release(id).await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}
#[tokio::test]
#[ignore = "explicit isolated actual target bytes, policy and host drift stop renewal without extending token"]
async fn actual_bytes_and_frozen_host_policy_refuse_renewal_and_remain_terminal() -> Result<()> {
    let mut f = Fixture::new().await?;
    let guard = f.guard(5, 20).await?;
    fs::create_dir(guard.source_target())?;
    fs::write(guard.source_target().join("owned-bytes"), vec![0_u8; 2048])?;
    let before = f.row(guard.id()).await?;
    ensure!(renew_acquisition(&mut f.db, &guard).await.is_err() && guard.check_live().is_err());
    ensure!(f.row(guard.id()).await? == before);
    let measured: i64 = sqlx::query_scalar(
        "SELECT source_used_bytes FROM edda_ingestion.resource_observation WHERE singleton",
    )
    .fetch_one(&mut f.db)
    .await?;
    ensure!(
        measured >= 2048,
        "renewal did not measure actual changed files"
    );
    f.release(guard.id()).await?;
    let guard = f.guard(5, 20).await?;
    let before = f.row(guard.id()).await?;
    sqlx::query("UPDATE edda_ingestion.resource_policy SET revision=revision+1 WHERE singleton")
        .execute(&mut f.db)
        .await?;
    ensure!(renew_acquisition(&mut f.db, &guard).await.is_err() && guard.check_live().is_err());
    ensure!(f.row(guard.id()).await? == before);
    f.release(guard.id()).await?;
    let guard = f.guard(5, 20).await?;
    let before = f.row(guard.id()).await?;
    sqlx::query(
        "UPDATE edda_ingestion.resource_policy SET pg_system_identifier='1' WHERE singleton",
    )
    .execute(&mut f.db)
    .await?;
    ensure!(renew_acquisition(&mut f.db, &guard).await.is_err() && guard.check_live().is_err());
    ensure!(f.row(guard.id()).await? == before);
    let valid: bool =
        sqlx::query_scalar("SELECT valid FROM edda_ingestion.resource_observation WHERE singleton")
            .fetch_one(&mut f.db)
            .await?;
    ensure!(!valid, "host drift restored a stale valid observation");
    f.cluster.assert_storage_bound()?;
    Ok(())
}
#[tokio::test]
#[ignore = "explicit isolated raw BEGIN refuses renewal before observation or caller transaction changes"]
async fn raw_begin_preserves_caller_rows_observation_and_existing_token() -> Result<()> {
    let mut f = Fixture::new().await?;
    let guard = f.guard(5, 20).await?;
    let before = f.state().await?;
    sqlx::query("CREATE TEMP TABLE renewal_sentinel(value integer) ON COMMIT PRESERVE ROWS")
        .execute(&mut f.db)
        .await?;
    sqlx::query("BEGIN").execute(&mut f.db).await?;
    sqlx::query("INSERT INTO renewal_sentinel VALUES(1)")
        .execute(&mut f.db)
        .await?;
    ensure!(renew_acquisition(&mut f.db, &guard).await.is_err() && guard.check_live().is_err());
    let retained: i64 = sqlx::query_scalar("SELECT count(*) FROM renewal_sentinel")
        .fetch_one(&mut f.db)
        .await?;
    ensure!(retained == 1);
    sqlx::query("ROLLBACK").execute(&mut f.db).await?;
    ensure!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM renewal_sentinel")
            .fetch_one(&mut f.db)
            .await?
            == 0
    );
    ensure!(f.state().await? == before);
    f.cluster.assert_storage_bound()?;
    Ok(())
}
#[tokio::test]
#[ignore = "explicit isolated v3 backup refuses expired renewed commitments until explicit release and fresh measurement"]
async fn backup_never_treats_cancelled_or_expired_renewed_tokens_as_free_capacity() -> Result<()> {
    let mut f = Fixture::new().await?;
    let guard = f.guard(1, 3).await?;
    let id = guard.id();
    ensure!(renew_acquisition(&mut f.db, &guard).await?["renewal_fence"] == 1);
    let archive = private::Archive::new(
        f.cluster.root(),
        "backup-raw",
        "backup-review",
        "backup-review-stream",
    )?;
    for path in [
        &archive.path,
        &archive.path.join("records"),
        &archive.path.join("batches"),
    ] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    private::private_write(&archive.path.join("store.lock"), b"")?;
    archive.legacy(&private::record(
        1,
        json!({"event":"Location","StarSystem":"PRIVATE renewed backup","StarPos":[0,0,0]}),
    ))?;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    ensure!(guard.check_live().is_err());
    drop(guard);
    let row = f.row(id).await?;
    let output = f.cluster.root().join("bundle");
    let options = BackupOptions {
        local: LocalTools {
            bin_dir: f.cluster.bin_dir().to_owned(),
            socket_dir: f.cluster.socket_dir(),
            same_host_untunneled_unix_socket: true,
        },
        archive_dir: archive.path,
        output_dir: output.clone(),
        limits: BackupLimits::default(),
    };
    ensure!(backup(&mut f.db, &options).await.is_err() && !output.exists());
    ensure!(
        f.row(id).await? == row,
        "backup removed or changed an outstanding renewed token"
    );
    f.release(id).await?;
    backup(&mut f.db, &options).await?;
    let manifest: Value = serde_json::from_slice(&fs::read(output.join("manifest.json"))?)?;
    ensure!(manifest["format_version"] == 3);
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated delayed COMMIT acknowledgement cannot revive expired cloned local guards"]
async fn delayed_commit_ack_keeps_successful_sql_extension_but_local_expiry_is_terminal()
-> Result<()> {
    tokio::time::timeout(Duration::from_secs(15),async {
        let mut f=Fixture::new().await?;let guard=Arc::new(f.guard(2,8).await?);let producer=guard.clone();let id=guard.id();
        let half=guard.next_lease_check()?;let old_deadline=half+Duration::from_secs(1);
        sqlx::raw_sql("CREATE FUNCTION edda_ingestion.owned_delay_renewal_commit() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$ BEGIN PERFORM pg_catalog.pg_advisory_xact_lock(19773129::pg_catalog.int8);RETURN NEW;END $$;REVOKE ALL ON FUNCTION edda_ingestion.owned_delay_renewal_commit() FROM PUBLIC;CREATE CONSTRAINT TRIGGER owned_delay_renewal_commit AFTER UPDATE ON edda_ingestion.resource_reservation DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN(NEW.renewal_fence>OLD.renewal_fence) EXECUTE FUNCTION edda_ingestion.owned_delay_renewal_commit()").execute(&mut f.db).await?;
        let mut blocker=f.database.connect().await?;
        sqlx::query("SELECT pg_catalog.pg_advisory_lock(19773129::pg_catalog.int8)").execute(&mut blocker).await?;
        tokio::time::sleep_until(tokio::time::Instant::from_std(half)).await;
        let options=f.database.options();let renewed=guard.clone();
        let task=tokio::spawn(async move {
            let mut db=PgConnection::connect_with(&options).await?;
            let result=renew_acquisition(&mut db,&renewed).await;
            db.close().await?;result
        });
        let mut waiting=false;
        for _ in 0..100 {
            waiting=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_locks WHERE locktype='advisory' AND classid=0 AND objid=19773129 AND objsubid=1 AND NOT granted)").fetch_one(&mut f.db).await?;
            if waiting {break;}
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        ensure!(waiting,"fixture never held the renewal COMMIT acknowledgement");
        tokio::time::sleep_until(tokio::time::Instant::from_std(old_deadline+Duration::from_millis(100))).await;
        ensure!(producer.check_live().is_err());
        sqlx::query("SELECT pg_catalog.pg_advisory_unlock(19773129::pg_catalog.int8)").execute(&mut blocker).await?;
        blocker.close().await?;
        ensure!(task.await?.is_err(),"late acknowledgement revived local work");
        ensure!(guard.check_live().is_err()&&producer.check_progress(0,0).is_err());
        let extended:bool=sqlx::query_scalar("SELECT renewal_fence=1 AND expires_at>clock_timestamp() FROM edda_ingestion.resource_reservation WHERE id=$1::pg_catalog.text::pg_catalog.uuid").bind(id.to_string()).fetch_one(&mut f.db).await?;
        ensure!(extended,"fixture did not retain a committed still-live SQL extension");
        let before=f.row(id).await?;observe_resources(&mut f.db).await?;
        let stale:Value=sqlx::query_scalar("SELECT edda_ingestion.renew_resources($1::pg_catalog.text::pg_catalog.uuid,0,$2)").bind(id.to_string()).bind(guard.policy_revision()).fetch_one(&mut f.db).await?;
        ensure!(stale["reason"]=="resource_renewal_fence_changed"&&f.row(id).await?==before);
        let state=f.state().await?;ensure!(renew_acquisition(&mut f.db,&guard).await.is_err()&&f.state().await?==state);
        f.cluster.assert_storage_bound()?;Ok::<_,anyhow::Error>(())
    }).await??;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated Rust operator authorization precedes observation invalidation"]
async fn rust_renewal_refuses_downscoped_current_before_committing_any_observation() -> Result<()> {
    let mut f = Fixture::new().await?;
    let guard = f.guard(5, 20).await?;
    let before = f.state().await?;
    sqlx::query(&format!("SET ROLE {}", f.roles.ingestion_owner))
        .execute(&mut f.db)
        .await?;
    let result = renew_acquisition(&mut f.db, &guard).await;
    sqlx::query("RESET ROLE").execute(&mut f.db).await?;
    ensure!(
        result.is_err(),
        "nonoperator current identity renewed through trusted session"
    );
    ensure!(
        f.state().await? == before,
        "unauthorized Rust renewal committed an observation before rejection"
    );
    f.cluster.assert_storage_bound()?;
    Ok(())
}
