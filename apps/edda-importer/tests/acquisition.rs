#[path = "../../../crates/edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../../crates/edda-ingestion/tests/common/resources.rs"]
#[allow(dead_code)]
mod resources;
use anyhow::{Context, Result, ensure};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    process::Command,
    task::JoinHandle,
};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Result<Self> {
        let path =
            std::env::temp_dir().join(format!("edda-acquisition-proof-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn command(binary: &str, database: &str) -> Command {
    let binary = match binary {
        "extract" => env!("CARGO_BIN_EXE_edda-importer"),
        "region" => env!("CARGO_BIN_EXE_edda-region-prepare"),
        "register" => env!("CARGO_BIN_EXE_edda-import-work"),
        _ => unreachable!(),
    };
    let mut command = Command::new(binary);
    command
        .args(["--database", database])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}
async fn run(mut command: Command, success: bool) -> Result<Output> {
    let output = tokio::time::timeout(Duration::from_secs(12), command.output())
        .await
        .context("synthetic acquisition process deadline exceeded")??;
    ensure!(
        output.stdout.len() <= 65536 && output.stderr.len() <= 65536,
        "synthetic process output exceeds bound"
    );
    ensure!(
        output.status.success() == success,
        "unexpected acquisition status: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}
async fn count(db: &mut PgConnection, table: &str) -> Result<i64> {
    ensure!(
        [
            "resource_reservation",
            "source_reference",
            "source_access",
            "source_scope"
        ]
        .contains(&table)
    );
    Ok(
        sqlx::query_scalar(&format!("SELECT count(*) FROM edda_ingestion.{table}"))
            .fetch_one(db)
            .await?,
    )
}
async fn recover(db: &mut PgConnection) -> Result<()> {
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id::text FROM edda_ingestion.resource_reservation")
            .fetch_all(&mut *db)
            .await?;
    for id in ids {
        edda_ingestion::release_resources(db, id.parse()?).await?;
    }
    ensure!(edda_ingestion::observe_resources(db).await?["allowed"] == true);
    Ok(())
}
fn extract_command(
    database: &str,
    input: &Path,
    center: &Path,
    output: &Path,
    stage: &Path,
) -> Command {
    let mut command = command("extract", database);
    command
        .args(["--source", "spansh", "--resource-seconds", "10", "--input"])
        .arg(input)
        .arg("--center-file")
        .arg(center)
        .arg("--output-dir")
        .arg(output)
        .arg("--resource-staging-dir")
        .arg(stage);
    command
}

#[tokio::test]
#[ignore = "disposable measured resource roots and actual extractor/register CLI preflight, cleanup ownership and explicit development"]
async fn extraction_and_registration_require_measurement_and_preserve_owned_cleanup() -> Result<()>
{
    let database = TestDatabase::create().await?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let temp = Temp::new()?;
    let input = temp.0.join("input.json");
    let center = temp.0.join("center.json");
    fs::write(&input,br#"[{"id64":42,"name":"Synthetic","coords":{"x":0,"y":0,"z":0},"bodies":[{"bodyId":1,"name":"Synthetic 1","isLandable":true,"materials":{"Polonium":1.1}}]}]"#)?;
    fs::write(&center, br#"{"x":0,"y":0,"z":0}"#)?;
    // Missing policy must fail before even opening a nonexistent input/center.
    let outside = temp.0.join("outside");
    let stage = temp.0.join("stage");
    let failure = run(
        extract_command(
            database.name(),
            &temp.0.join("missing-input"),
            &temp.0.join("missing-center"),
            &outside,
            &stage,
        ),
        false,
    )
    .await?;
    ensure!(
        !String::from_utf8_lossy(&failure.stderr).contains("open source artifact")
            && !outside.exists()
            && !stage.exists()
            && count(&mut admin, "resource_reservation").await? == 0
    );
    let resource = resources::ResourceFixture::install(&mut admin).await?;
    let output = resource.policy.source_root.join("extract");
    let stage = resource.policy.staging_root.join("extract-work");
    run(
        extract_command(database.name(), &input, &center, &output, &stage),
        true,
    )
    .await?;
    ensure!(
        output.join("manifest.json").is_file()
            && !stage.exists()
            && count(&mut admin, "resource_reservation").await? == 0
    );
    let manifest: Value = serde_json::from_slice(&fs::read(output.join("manifest.json"))?)?;
    ensure!(
        manifest["normalizer_revision"] == 4
            && manifest["source_capabilities"]["mapping_revision"] == 4
            && manifest["limits"]["max_output_bytes"] == 64 * 1024 * 1024
    );
    // Known completion invalidates the physical sample until explicit observe.
    let valid: bool =
        sqlx::query_scalar("SELECT valid FROM edda_ingestion.resource_observation WHERE singleton")
            .fetch_one(&mut admin)
            .await?;
    ensure!(!valid);
    let next = resource.policy.source_root.join("next");
    let next_stage = resource.policy.staging_root.join("next-work");
    run(
        extract_command(database.name(), &input, &center, &next, &next_stage),
        false,
    )
    .await?;
    ensure!(!next.exists() && !next_stage.exists());
    edda_ingestion::observe_resources(&mut admin).await?;
    let mut register = command("register", database.name());
    register
        .arg("--resource-staging-dir")
        .arg(resource.policy.staging_root.join("register-work"))
        .args(["register", "--extract-dir"])
        .arg(&output);
    run(register, true).await?;
    ensure!(
        count(&mut admin, "source_reference").await? == 1
            && count(&mut admin, "resource_reservation").await? == 0
    );
    edda_ingestion::observe_resources(&mut admin).await?;
    // A preexisting explicit stage is never owned and must survive CREATE refusal.
    fs::create_dir(&next_stage)?;
    fs::write(next_stage.join("keep"), b"operator owned")?;
    run(
        extract_command(database.name(), &input, &center, &next, &next_stage),
        false,
    )
    .await?;
    ensure!(
        !next.exists()
            && fs::read(next_stage.join("keep"))? == b"operator owned"
            && count(&mut admin, "resource_reservation").await? == 1,
        "failure deleted unowned staging or silently released commitment"
    );
    recover(&mut admin).await?;
    let byte_output = resource.policy.source_root.join("byte-limited");
    let byte_stage = resource.policy.staging_root.join("byte-limited");
    let mut bounded = extract_command(database.name(), &input, &center, &byte_output, &byte_stage);
    bounded.args(["--resource-bytes", "1"]);
    run(bounded, false).await?;
    ensure!(
        !byte_output.exists()
            && !byte_stage.exists()
            && count(&mut admin, "resource_reservation").await? == 1
    );
    recover(&mut admin).await?;
    // Absolute roots, no parent traversal, and symlink escape are preflight gates.
    run(
        extract_command(
            database.name(),
            &input,
            &center,
            &outside,
            &resource.policy.staging_root.join("outside-work"),
        ),
        false,
    )
    .await?;
    let traversal = resource.policy.source_root.join("child/../escape");
    run(
        extract_command(
            database.name(),
            &input,
            &center,
            &traversal,
            &resource.policy.staging_root.join("parent-work"),
        ),
        false,
    )
    .await?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&temp.0, resource.policy.source_root.join("escape-link"))?;
        run(
            extract_command(
                database.name(),
                &input,
                &center,
                &resource.policy.source_root.join("escape-link/out"),
                &resource.policy.staging_root.join("link-work"),
            ),
            false,
        )
        .await?;
    }
    ensure!(count(&mut admin, "resource_reservation").await? == 0 && !outside.exists());
    // Pure legacy extraction is deliberately available only with explicit opt-in.
    let mut legacy = extract_command(
        "edda_test_deliberately_nonexistent",
        &input,
        &center,
        &outside,
        &temp.0.join("unused"),
    );
    legacy.arg("--allow-unmeasured-resources-for-development");
    run(legacy, true).await?;
    ensure!(outside.join("manifest.json").is_file());
    Ok(())
}

struct Server {
    url: String,
    task: JoinHandle<Result<()>>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Server {
    async fn start(database: &str, delay: bool, invalidate: bool) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        let database = database.to_owned();
        let task = tokio::spawn(async move {
            for n in 0..2 {
                let (mut socket, _) = listener.accept().await?;
                let mut header = vec![];
                while !header.ends_with(b"\r\n\r\n") {
                    ensure!(header.len() < 8192);
                    header.push(socket.read_u8().await?);
                }
                let body = if n == 0 {
                    json!({"id64":42,"name":"Synthetic","coords":{"x":0,"y":0,"z":0}})
                } else {
                    if delay {
                        tokio::time::sleep(Duration::from_secs(4)).await;
                    }
                    if invalidate {
                        use sqlx::Connection;
                        let mut db = sqlx::PgConnection::connect_with(
                            &sqlx::postgres::PgConnectOptions::new().database(&database),
                        )
                        .await?;
                        sqlx::query("UPDATE edda_ingestion.resource_observation SET valid=false WHERE singleton").execute(&mut db).await?;
                    }
                    json!({"id64":42,"name":"Synthetic","bodies":[{"bodyId":1,"name":"Synthetic 1","isLandable":true,"materials":{"Polonium":1.1}}]})
                };
                let body = serde_json::to_vec(&body)?;
                socket
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await?;
                socket.write_all(&body).await?;
            }
            Ok::<_, anyhow::Error>(())
        });
        Ok(Self { url, task })
    }
}
fn region_command(
    database: &str,
    server: &str,
    output: &Path,
    stage: &Path,
    seconds: u32,
) -> Command {
    let mut command = command("region", database);
    command
        .args([
            "--center-system",
            "Synthetic",
            "--radius-ly",
            "0",
            "--max-systems",
            "1",
            "--source-server",
            server,
            "--allow-source-loopback-http-for-development",
            "--resource-seconds",
        ])
        .arg(seconds.to_string())
        .arg("--resource-staging-dir")
        .arg(stage)
        .arg("--output-dir")
        .arg(output);
    command
}
#[tokio::test]
#[ignore = "disposable resource-backed real region CLI network deadline, DB postflight rejection and successful final publish"]
async fn region_checks_deadline_and_database_fence_before_publication() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let resource = resources::ResourceFixture::install(&mut admin).await?;
    for (label, delay, invalidate, seconds, success) in [
        ("deadline", true, false, 2, false),
        ("postflight", false, true, 10, false),
        ("success", false, false, 10, true),
    ] {
        let server = Server::start(database.name(), delay, invalidate).await?;
        let output = resource.policy.source_root.join(label);
        let stage = resource.policy.staging_root.join(label);
        let started = Instant::now();
        let result = run(
            region_command(database.name(), &server.url, &output, &stage, seconds),
            success,
        )
        .await?;
        if success {
            let report: Value = serde_json::from_slice(&result.stdout)?;
            ensure!(report["prepared_systems"] == 1 && report["coverage"]["status"] == "partial");
            ensure!(
                output.join("extracts/000/manifest.json").is_file()
                    && count(&mut admin, "resource_reservation").await? == 0
            );
        } else {
            ensure!(
                !output.exists()
                    && !stage.exists()
                    && count(&mut admin, "resource_reservation").await? == 1,
                "failed preparation published files or released its unknown commitment"
            );
            if delay {
                ensure!(
                    started.elapsed() < Duration::from_secs(4),
                    "lease deadline did not bound the HTTP wait"
                );
            }
            recover(&mut admin).await?;
        }
        ensure!(!stage.exists());
    }
    Ok(())
}

#[tokio::test]
#[ignore = "disposable actual Register process deadline at transaction commit rolls back prior metadata writes"]
async fn registration_expiry_rolls_back_and_keeps_recovery_commitment() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let resource = resources::ResourceFixture::install(&mut admin).await?;
    let source = common::Extract::new(
        json!([common::body(
            1,
            "Synthetic 1",
            json!([]),
            json!({"polonium":1})
        )]),
        "guarded-register",
    )?;
    let target = resource.policy.source_root.join("prepared");
    fs::create_dir(&target)?;
    for file in ["manifest.json", "systems.jsonl"] {
        fs::copy(source.0.join(file), target.join(file))?;
    }
    edda_ingestion::observe_resources(&mut admin).await?;
    let guard = edda_ingestion::begin_acquisition(
        &mut admin,
        &target,
        &resource.policy.staging_root.join("wrong-source-check"),
        1048576,
        10,
    )
    .await?;
    let wrong = edda_ingestion::PreparedSource::inspect(&source.0)?;
    ensure!(
        edda_ingestion::register_prepared_source_guarded(&mut admin, &wrong, &guard)
            .await
            .is_err(),
        "guarded registration accepted a different unmeasured source"
    );
    edda_ingestion::finish_acquisition(&mut admin, guard).await?;
    edda_ingestion::observe_resources(&mut admin).await?;
    sqlx::raw_sql("CREATE FUNCTION edda_ingestion.delay_registration_test() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_catalog.pg_sleep(1.2);RETURN NEW;END $$;CREATE TRIGGER delay_registration_test BEFORE INSERT ON edda_ingestion.source_access FOR EACH ROW EXECUTE FUNCTION edda_ingestion.delay_registration_test();").execute(&mut admin).await?;
    let mut register = command("register", database.name());
    register
        .args(["--resource-seconds", "1", "--resource-staging-dir"])
        .arg(resource.policy.staging_root.join("registration"))
        .args(["register", "--extract-dir"])
        .arg(&target);
    let failure = run(register, false).await?;
    ensure!(String::from_utf8_lossy(&failure.stderr).contains("expired"));
    for table in ["source_reference", "source_access", "source_scope"] {
        ensure!(
            count(&mut admin, table).await? == 0,
            "expired registration committed partial metadata"
        );
    }
    ensure!(
        count(&mut admin, "resource_reservation").await? == 1
            && target.join("systems.jsonl").is_file()
    );
    Ok(())
}

#[test]
fn inspect_deadline_callback_is_checked_inside_bounded_source_reads() -> Result<()> {
    let source = common::Extract::new(
        json!([common::body(1, "Synthetic", json!([]), json!({}))]),
        "inspect-control",
    )?;
    let checks = std::cell::Cell::new(0usize);
    let result = edda_ingestion::PreparedSource::inspect_with_check(&source.0, || {
        checks.set(checks.get() + 1);
        ensure!(checks.get() < 4, "synthetic deadline");
        Ok(())
    });
    ensure!(result.is_err() && checks.get() == 4);
    ensure!(edda_ingestion::PreparedSource::inspect(&source.0).is_ok());
    #[cfg(unix)]
    {
        let elsewhere = Temp::new()?;
        fs::rename(
            source.0.join("manifest.json"),
            elsewhere.0.join("manifest.json"),
        )?;
        std::os::unix::fs::symlink(
            elsewhere.0.join("manifest.json"),
            source.0.join("manifest.json"),
        )?;
        ensure!(
            edda_ingestion::PreparedSource::inspect(&source.0).is_err(),
            "source inspection followed a file symlink outside its measured directory"
        );
    }
    Ok(())
}
