#![cfg(unix)]
#[path = "../../../crates/edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../../crates/edda-cache/tests/support/mod.rs"]
mod fixture;
#[path = "../../../crates/edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Context, Result, ensure};
use edda_cache::http::DemandClient;
use edda_domain::{CoarseInterest, CommanderId, PositionLy};
use edda_test_support::TestDatabase;
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
};

struct Temp(PathBuf);
impl Temp {
    fn new(database: &str) -> Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let path = std::env::temp_dir().join(format!("{database}_cache_process"));
        std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
const TOKEN: &str = "synthetic-cache-process-authentication-token";
fn command(database: &str, token: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_edda-cache-controller"));
    command
        .args([
            "--database",
            database,
            "--bind",
            "127.0.0.1:0",
            "--demand-token-file",
        ])
        .arg(token)
        .args(["--tick-seconds", "1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}
async fn start(
    database: &str,
    login: &str,
    token: &std::path::Path,
) -> Result<(Child, DemandClient)> {
    let mut child = command(database, token).env("PGUSER", login).spawn()?;
    let stderr = child.stderr.take().context("missing child stderr")?;
    let mut lines = BufReader::new(stderr).lines();
    let address = tokio::time::timeout(Duration::from_secs(8), async {
        while let Some(line) = lines.next_line().await? {
            ensure!(!line.contains(TOKEN), "service logged its credential");
            if let Some(address) = line.strip_prefix("cache_controller development=false bind=") {
                return Ok::<_, anyhow::Error>(address.to_owned());
            }
        }
        anyhow::bail!("controller exited before verified startup")
    })
    .await??;
    // Drain redacted diagnostics without retaining/logging private payloads.
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
    Ok((
        child,
        DemandClient::new(&format!("http://{address}"), TOKEN.into(), true)?,
    ))
}
async fn wait_backend_exit(admin: &mut sqlx::PgConnection, login: &str) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(8),async {
        loop {
            let n:i64=sqlx::query_scalar("SELECT count(*) FROM pg_catalog.pg_stat_activity WHERE datname=current_database() AND usename=$1 AND application_name='edda-cache-controller'").bind(login).fetch_one(&mut *admin).await?;
            if n==0{return Ok::<_,anyhow::Error>(());}tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await??;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL restricted controller startup, crash and restart proof"]
async fn restricted_controller_restarts_and_rolls_back_inflight_admission_after_kill() -> Result<()>
{
    let mut database = TestDatabase::create().await?;
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let login = format!("{}_login", database.name());
    let mut cleanup = roles.names();
    cleanup.push(login.clone());
    database.register_role_cleanup(cleanup)?;
    let temp = Temp::new(database.name())?;
    let token = temp.0.join("demand.token");
    {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&token)?;
        file.write_all(TOKEN.as_bytes())?;
    }
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let _resources = resources::ResourceFixture::install(&mut admin).await?;
    edda_cache::configure(&mut admin, &fixture::policy(), None).await?;
    let public = common::Extract::for_system(
        42,
        "Public",
        PositionLy {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        serde_json::Value::Null,
        "controller-public-point",
    )?;
    edda_catalog::load_extract(&mut admin, &public.0).await?;
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &login, "cache").await?;
    edda_cache::update_interest(
        &mut admin,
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
            received_at_unix: Some(1792950000),
            transport_gap: false,
        },
    )
    .await?;
    // Operator credentials are rejected by default before any listener starts.
    let rejected = tokio::time::timeout(
        Duration::from_secs(8),
        command(database.name(), &token).output(),
    )
    .await??;
    ensure!(
        !rejected.status.success() && !String::from_utf8_lossy(&rejected.stderr).contains(TOKEN)
    );
    let request = fixture::request(0.0, 0.0, "controller-key-0001");
    let (mut first, client) = start(database.name(), &login, &token).await?;
    let accepted = client.submit(&request).await;
    ensure!(
        accepted.status == "accepted",
        "restricted HTTP admission failed: {}",
        accepted.reason
    );
    let pid = i32::try_from(first.id().context("child already exited")?)?;
    ensure!(unsafe { libc::kill(pid, libc::SIGINT) } == 0);
    ensure!(
        tokio::time::timeout(Duration::from_secs(8), first.wait())
            .await??
            .success(),
        "graceful shutdown failed"
    );
    wait_backend_exit(&mut admin, &login).await?;
    let (mut second, client) = start(database.name(), &login, &token).await?;
    let repeated = client.submit(&request).await;
    ensure!(
        repeated.status == "coalesced" && repeated.demand_id == accepted.demand_id,
        "restart lost durable idempotency/context"
    );
    // Hold a new admission inside its transaction, confirm that backend state,
    // then kill only this test-owned child. No acceptance may escape the crash.
    sqlx::raw_sql("CREATE FUNCTION edda_cache.zz_delay_admit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_catalog.pg_sleep(1);RETURN NEW;END $$;CREATE TRIGGER zz_delay_admit BEFORE INSERT ON edda_cache.demand FOR EACH ROW EXECUTE FUNCTION edda_cache.zz_delay_admit();").execute(&mut admin).await?;
    let inflight = tokio::spawn(async move {
        client
            .submit(&fixture::request(1000.0, 0.0, "controller-key-0002"))
            .await
    });
    tokio::time::timeout(Duration::from_secs(5),async {
        loop {
            let sleeping:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity WHERE datname=current_database() AND usename=$1 AND application_name='edda-cache-controller' AND state='active' AND wait_event='PgSleep')").bind(&login).fetch_one(&mut admin).await?;
            if sleeping{return Ok::<_,anyhow::Error>(());}tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await??;
    second.start_kill()?;
    let _ = tokio::time::timeout(Duration::from_secs(8), second.wait()).await??;
    ensure!(
        inflight.await?.status == "unavailable",
        "crashed uncommitted demand was acknowledged"
    );
    wait_backend_exit(&mut admin, &login).await?;
    sqlx::raw_sql("DROP TRIGGER zz_delay_admit ON edda_cache.demand;DROP FUNCTION edda_cache.zz_delay_admit();").execute(&mut admin).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_cache.demand")
        .fetch_one(&mut admin)
        .await?;
    ensure!(count == 1, "crash published partial intent");
    let (mut third, client) = start(database.name(), &login, &token).await?;
    ensure!(client.submit(&request).await.demand_id == accepted.demand_id);
    ensure!(
        client
            .submit(&fixture::request(1000.0, 0.0, "controller-key-0002"))
            .await
            .status
            == "accepted",
        "rolled-back rate/admission state prevented retry"
    );
    third.start_kill()?;
    let _ = tokio::time::timeout(Duration::from_secs(8), third.wait()).await??;
    wait_backend_exit(&mut admin, &login).await?;
    ensure!(
        edda_catalog::catalog_generation(&mut admin).await? == 1,
        "controller startup/recovery mutated public facts"
    );
    Ok(())
}
