#[path = "../../../crates/edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../../crates/edda-cache/tests/support/mod.rs"]
#[allow(dead_code)]
mod fixture;
#[path = "../../../crates/edda-ingestion/tests/common/resources.rs"]
#[allow(dead_code)]
mod resources;
#[path = "../src/broad/witness.rs"]
mod witness;
use anyhow::{Result, ensure};
use edda_domain::{CoarseInterest, CommanderId, PositionLy, SystemId};
use edda_ingestion::broad;
use edda_test_support::TestDatabase;
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    process::{Output, Stdio},
    sync::Arc,
    time::Duration,
};
use tokio::process::Command;

fn interest(x: f64, revision: u64) -> Result<CoarseInterest> {
    Ok(CoarseInterest {
        schema_version: 1,
        commander_id: CommanderId::new("synthetic")?,
        source_generation: "b".repeat(64),
        source_revision: revision,
        confirmed_position: Some(PositionLy { x, y: 0.0, z: 0.0 }),
        observed_at: Some("2000-01-01T00:00:00Z".into()),
        received_at_unix: Some(946684800),
        transport_gap: false,
    })
}
async fn setup(db: &mut PgConnection) -> Result<resources::ResourceFixture> {
    edda_runtime::migrate(db).await?;
    edda_runtime::migrate(db).await?;
    let resource = resources::ResourceFixture::install(db).await?;
    edda_cache::configure(db, &fixture::policy(), None).await?;
    edda_cache::update_interest(db, &interest(0.0, 1)?).await?;
    Ok(resource)
}
fn row(id: u64, x: f64) -> Value {
    json!({"id64":id,"name":format!("Public {id}"),"coords":{"x":x,"y":0,"z":0},"bodies":[{"bodyId":1,"name":format!("Public {id} 1"),"isLandable":true,"materials":{"Polonium":1.1}}]})
}
fn source(path: &Path, rows: &[Value], gzip: bool) -> Result<String> {
    let raw = serde_json::to_vec(rows)?;
    if gzip {
        let mut out = GzEncoder::new(fs::File::create(path)?, Compression::fast());
        out.write_all(&raw)?;
        out.finish()?;
    } else {
        fs::write(path, raw)?;
    }
    Ok(format!("{:x}", Sha256::digest(fs::read(path)?)))
}
fn command(db: &str, input: &Path, sha: &str, output: &Path, stage: &Path) -> Command {
    command_chunk(db, input, sha, output, stage, 1)
}
fn command_chunk(
    db: &str,
    input: &Path,
    sha: &str,
    output: &Path,
    stage: &Path,
    records: u32,
) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_edda-broad-scan"));
    command
        .args([
            "--database",
            db,
            "run",
            "--resource-seconds",
            "60",
            "--chunk-records",
        ])
        .arg(records.to_string())
        .arg("--input")
        .arg(input)
        .args(["--artifact-sha256", sha, "--output-dir"])
        .arg(output)
        .arg("--resource-staging-dir")
        .arg(stage)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}
async fn run(mut command: Command, success: bool) -> Result<Output> {
    let output = tokio::time::timeout(Duration::from_secs(20), command.output()).await??;
    ensure!(output.stdout.len() <= 65536 && output.stderr.len() <= 65536);
    ensure!(
        output.status.success() == success,
        "unexpected broad scan status: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}
async fn latest(db: &mut PgConnection) -> Result<broad::Run> {
    let id: String = sqlx::query_scalar(
        "SELECT id::text FROM edda_ingestion.broad_scan_run ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&mut *db)
    .await?;
    broad::read(db, id.parse()?).await
}
async fn recover(db: &mut PgConnection) -> Result<()> {
    let tokens: Vec<String> =
        sqlx::query_scalar("SELECT id::text FROM edda_ingestion.resource_reservation")
            .fetch_all(&mut *db)
            .await?;
    for token in tokens {
        edda_ingestion::release_resources(db, token.parse()?).await?;
    }
    ensure!(edda_ingestion::observe_resources(db).await?["allowed"] == true);
    Ok(())
}
async fn body_addresses(db: &mut PgConnection) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar("SELECT DISTINCT s.system_address::text FROM edda_catalog.body_observation b JOIN edda_catalog.body_catalog c ON c.id=b.body_id JOIN edda_catalog.system_catalog s ON s.id=c.system_id ORDER BY 1").fetch_all(db).await?)
}

#[tokio::test]
#[ignore = "actual bounded BroadScan process, shuffled source, frozen cache selection and partial public coverage on disposable SQL"]
async fn source_order_does_not_control_geographic_admission_and_interest_is_frozen() -> Result<()> {
    for reverse in [false, true] {
        let mut database = TestDatabase::create().await?;
        let mut db = database.connect().await?;
        let resource = setup(&mut db).await?;
        edda_cache::update_interest(&mut db, &interest(0.000001, 2)?).await?;
        let pinned = common::Extract::for_system(
            900,
            "Pinned",
            PositionLy {
                x: 5000.0,
                y: 0.0,
                z: 0.0,
            },
            json!([]),
            "broad-pin",
        )?;
        edda_catalog::load_extract(&mut db, &pinned.0).await?;
        let id: i64 = sqlx::query_scalar(
            "SELECT id FROM edda_catalog.system_catalog WHERE system_address=900",
        )
        .fetch_one(&mut db)
        .await?;
        edda_cache::set_pin(&mut db, SystemId::new(id)?, true).await?;
        let scope =
            edda_cache::AuthScope::authenticated("broad-fixture", CommanderId::new("synthetic")?)?;
        edda_cache::admit(
            &mut db,
            &scope,
            &fixture::request(1000.0, 10.0, "broad-scan-demand-key"),
        )
        .await?;
        let next = serde_json::to_string(&interest(9000.0, 3)?)?;
        sqlx::raw_sql(&format!("CREATE FUNCTION edda_ingestion.change_interest_during_scan() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM edda_cache.accept_interest('{next}'::jsonb);UPDATE edda_cache.demand SET state='expired',expires_at=clock_timestamp()-interval '1 second';RETURN NEW;END $$;CREATE TRIGGER change_interest_during_scan BEFORE UPDATE ON edda_ingestion.broad_scan_run FOR EACH ROW WHEN (OLD.committed_records=0 AND NEW.committed_records>0) EXECUTE FUNCTION edda_ingestion.change_interest_during_scan();")).execute(&mut db).await?;
        let mut rows = vec![
            row(42, 0.0),
            row(u64::MAX, 9000.0),
            row(43, 150.0),
            row(44, 1000.0),
            row(900, 5000.0),
        ];
        if reverse {
            rows.reverse();
        }
        let input = resource.policy.source_root.join("artifact.json.gz");
        let sha = source(&input, &rows, true)?;
        edda_ingestion::observe_resources(&mut db).await?;
        ensure!(broad::backup_quiescent(&mut db).await?);
        let output = resource.policy.source_root.join("report");
        let stage = resource.policy.staging_root.join("scan");
        let result = run(
            command(database.name(), &input, &sha, &output, &stage),
            true,
        )
        .await?;
        let report: Value = serde_json::from_slice(&result.stdout)?;
        ensure!(
            report["state"] == "complete"
                && report["verified_eof"] == true
                && report["coverage"] == "partial"
                && report["progress"]["committed_records"] == 5
                && report["progress"]["admitted_systems"] == 4
        );
        ensure!(
            body_addresses(&mut db).await? == vec!["42", "43", "44", "900"],
            "frozen near/pin/request selection changed with input order or live interest"
        );
        let far:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_catalog.system_catalog s JOIN edda_catalog.system_positions p ON p.system_id=s.id WHERE s.system_address=18446744073709551615 AND p.x_ly=9000)").fetch_one(&mut db).await?;
        ensure!(
            far,
            "unadmitted permanent identity/coordinates were discarded"
        );
        let current = latest(&mut db).await?;
        ensure!(
            current.plan.selection["interest"]["confirmed_position"]["x"] == 0.000001
                && current.plan.selection["demands"].as_array().unwrap().len() == 1
        );
        let complete:i64=sqlx::query_scalar("SELECT count(*) FROM edda_catalog.source_system_coverage c JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE a.source_sha256=$1 AND (c.status='complete' OR a.manifest->'source_scan_complete'='true'::jsonb)").bind(&sha).fetch_one(&mut db).await?;
        ensure!(
            complete == 0,
            "prefix chunk claimed complete source coverage"
        );
        ensure!(
            !stage.exists()
                && fs::read_dir(&output)?.count() == 1
                && output.join("scan-report.json").is_file()
                && !broad::backup_quiescent(&mut db).await?
        );
        let reservations: i64 =
            sqlx::query_scalar("SELECT count(*) FROM edda_ingestion.resource_reservation")
                .fetch_one(&mut db)
                .await?;
        ensure!(reservations == 0);
        ensure!(
            !report.to_string().contains("confirmed_position")
                && !report.to_string().contains("commander_id")
        );
        if !reverse {
            let roles = edda_runtime::RoleSet::with_prefix(database.name());
            let reader = format!("{}_reader_login", database.name());
            let importer = format!("{}_importer_login", database.name());
            let mut cleanup = roles.names();
            cleanup.extend([reader.clone(), importer.clone()]);
            database.register_role_cleanup(cleanup)?;
            edda_runtime::configure_roles(&mut db, &roles).await?;
            for (login, capability) in [(&reader, "reader"), (&importer, "importer")] {
                edda_runtime::authorize_login(&mut db, login, capability).await?;
                let mut scoped =
                    PgConnection::connect_with(&database.options().username(login)).await?;
                ensure!(
                    sqlx::query("SELECT * FROM edda_ingestion.broad_scan_run")
                        .execute(&mut scoped)
                        .await
                        .is_err(),
                    "runtime read private frozen scan metadata"
                );
            }
            let mut denied = command(
                database.name(),
                &input,
                &sha,
                &resource.policy.source_root.join("denied"),
                &resource.policy.staging_root.join("denied"),
            );
            denied.env("PGUSER", importer);
            run(denied, false).await?;
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "actual BroadScan rollback-after-merge, zero replay/prefix fencing, wrong artifact and bounded detail continuation"]
async fn failed_chunk_rolls_back_then_resume_replays_from_zero_without_duplicate_publication()
-> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    let resource = setup(&mut db).await?;
    let input = resource.policy.source_root.join("artifact.json.gz");
    let sha = source(
        &input,
        &(1..=8).map(|id| row(id, 0.0)).collect::<Vec<_>>(),
        true,
    )?;
    edda_ingestion::observe_resources(&mut db).await?;
    sqlx::raw_sql("CREATE FUNCTION edda_ingestion.fail_broad_checkpoint() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'test failure after catalog merges';END $$;CREATE TRIGGER fail_broad_checkpoint BEFORE UPDATE ON edda_ingestion.broad_scan_run FOR EACH ROW WHEN (NEW.committed_records>=4 AND OLD.committed_records<4) EXECUTE FUNCTION edda_ingestion.fail_broad_checkpoint();").execute(&mut db).await?;
    let output = resource.policy.source_root.join("report");
    let stage = resource.policy.staging_root.join("scan");
    run(
        command(database.name(), &input, &sha, &output, &stage),
        false,
    )
    .await?;
    let failed = latest(&mut db).await?;
    ensure!(
        failed.state == "failed"
            && failed.progress.committed_records == 3
            && !stage.exists()
            && !output.exists()
    );
    let systems: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.system_catalog")
        .fetch_one(&mut db)
        .await?;
    ensure!(
        systems == 3 && body_addresses(&mut db).await?.len() == 3,
        "uncheckpointed catalog chunk escaped rollback"
    );
    sqlx::raw_sql("DROP TRIGGER fail_broad_checkpoint ON edda_ingestion.broad_scan_run;DROP FUNCTION edda_ingestion.fail_broad_checkpoint();").execute(&mut db).await?;
    recover(&mut db).await?;
    // A wrong claimed artifact cannot resume the existing run or add public rows.
    let mut wrong = command(database.name(), &input, &"a".repeat(64), &output, &stage);
    wrong.arg("--resume-run").arg(failed.id.to_string());
    run(wrong, false).await?;
    ensure!(latest(&mut db).await?.progress == failed.progress);
    recover(&mut db).await?;
    sqlx::query(
        "UPDATE edda_ingestion.broad_scan_run SET prefix_sha256=$2 WHERE id=$1::text::uuid",
    )
    .bind(failed.id.to_string())
    .bind("f".repeat(64))
    .execute(&mut db)
    .await?;
    let mut mismatch = command(database.name(), &input, &sha, &output, &stage);
    mismatch.arg("--resume-run").arg(failed.id.to_string());
    run(mismatch, false).await?;
    ensure!(
        body_addresses(&mut db).await?.len() == 3,
        "mismatched replay prefix was remerged"
    );
    recover(&mut db).await?;
    sqlx::query(
        "UPDATE edda_ingestion.broad_scan_run SET prefix_sha256=$2 WHERE id=$1::text::uuid",
    )
    .bind(failed.id.to_string())
    .bind(&failed.progress.prefix_sha256)
    .execute(&mut db)
    .await?;
    edda_cache::update_interest(&mut db, &interest(10000.0, 2)?).await?;
    let mut resumed = command(database.name(), &input, &sha, &output, &stage);
    resumed.arg("--resume-run").arg(failed.id.to_string());
    let done = run(resumed, true).await?;
    let report: Value = serde_json::from_slice(&done.stdout)?;
    ensure!(
        report["progress"]["committed_records"] == 8
            && report["state"] == "complete"
            && body_addresses(&mut db).await?.len() == 8
    );
    let bodies: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.body_observation")
        .fetch_one(&mut db)
        .await?;
    ensure!(bodies == 8, "replay duplicated committed body observations");
    // A new bounded scan can continue identities after its detail budget ends.
    recover(&mut db).await?;
    edda_cache::update_interest(&mut db, &interest(0.0, 3)?).await?;
    let bounded_output = resource.policy.source_root.join("bounded-report");
    let bounded_stage = resource.policy.staging_root.join("bounded-stage");
    let input2 = resource.policy.source_root.join("bounded.json");
    let sha2 = source(
        &input2,
        &(100..108).map(|id| row(id, 0.0)).collect::<Vec<_>>(),
        false,
    )?;
    edda_ingestion::observe_resources(&mut db).await?;
    let mut bounded = command(
        database.name(),
        &input2,
        &sha2,
        &bounded_output,
        &bounded_stage,
    );
    bounded.args(["--max-detail-systems", "2"]);
    let report: Value = serde_json::from_slice(&run(bounded, true).await?.stdout)?;
    ensure!(
        report["progress"]["committed_records"] == 8
            && report["progress"]["admitted_systems"] == 2
            && report["progress"]["deferred_systems"] == 6
            && report["coverage"] == "partial"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "authenticated source witness rejects modified raw chunk before exposing bytes, including tampered on-disk witness"]
async fn source_bytes_are_authenticated_before_the_parser_can_observe_a_changed_chunk() -> Result<()>
{
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    let resource = resources::ResourceFixture::install(&mut db).await?;
    let input = resource.policy.source_root.join("bytes.bin");
    let raw = vec![49u8; witness::BLOCK * 2 + 17];
    fs::write(&input, &raw)?;
    edda_ingestion::observe_resources(&mut db).await?;
    let output = resource.policy.source_root.join("report");
    let stage = resource.policy.staging_root.join("witness");
    fs::create_dir(&stage)?;
    let guard =
        Arc::new(edda_ingestion::begin_acquisition(&mut db, &output, &stage, 1048576, 30).await?);
    let witness_file = stage.join("integrity.bin");
    let witness = witness::build(
        &input,
        &witness_file,
        &format!("{:x}", Sha256::digest(&raw)),
        raw.len() as u64,
        &guard,
    )?;
    let mut changed = fs::OpenOptions::new().write(true).open(&input)?;
    changed.seek(SeekFrom::Start(witness::BLOCK as u64 + 10))?;
    changed.write_all(b"X")?;
    changed.sync_all()?;
    let mut forged = fs::OpenOptions::new().write(true).open(&witness_file)?;
    forged.seek(SeekFrom::Start(32))?;
    forged.write_all(&Sha256::digest(
        &fs::read(&input)?[witness::BLOCK..witness::BLOCK * 2],
    ))?;
    let mut reader = witness.reader(guard);
    let mut first = vec![0; witness::BLOCK];
    reader.read_exact(&mut first)?;
    ensure!(first == raw[..witness::BLOCK]);
    let mut next = [0xaa; 64];
    ensure!(
        reader.read(&mut next).is_err() && next == [0xaa; 64] && reader.verified_eof().is_err(),
        "unverified modified bytes reached the consumer"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "actual BroadScan rejects unmeasured/incorrect artifact and preserves valid partial progress before truncated gzip EOF"]
async fn source_failure_never_certifies_eof_or_discards_committed_prefix() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    let resource = setup(&mut db).await?;
    let outside = resource.root.join("unmeasured.json");
    let sha = source(&outside, &[row(1, 0.0)], false)?;
    let output = resource.policy.source_root.join("report");
    let stage = resource.policy.staging_root.join("scan");
    run(
        command(database.name(), &outside, &sha, &output, &stage),
        false,
    )
    .await?;
    ensure!(broad::backup_quiescent(&mut db).await? && !stage.exists());
    let input = resource.policy.source_root.join("artifact.json");
    source(&input, &[row(1, 0.0)], false)?;
    edda_ingestion::observe_resources(&mut db).await?;
    run(
        command(database.name(), &input, &"a".repeat(64), &output, &stage),
        false,
    )
    .await?;
    let first = latest(&mut db).await?;
    ensure!(
        first.state == "failed"
            && first.progress.committed_records == 0
            && body_addresses(&mut db).await?.is_empty()
    );
    recover(&mut db).await?;
    let mut rows = (1..=80).map(|id| row(id, 0.0)).collect::<Vec<_>>();
    for row in &mut rows {
        row["padding"] = json!("p".repeat(1200));
    }
    let input = resource.policy.source_root.join("truncated.gz");
    source(&input, &rows, true)?;
    let mut raw = fs::read(&input)?;
    raw.truncate(raw.len() - 8);
    fs::write(&input, &raw)?;
    let sha = format!("{:x}", Sha256::digest(&raw));
    edda_ingestion::observe_resources(&mut db).await?;
    run(
        command_chunk(database.name(), &input, &sha, &output, &stage, 8),
        false,
    )
    .await?;
    let failed = latest(&mut db).await?;
    ensure!(
        failed.state == "failed"
            && failed.progress.committed_records > 0
            && !output.exists()
            && !stage.exists()
    );
    let eof: bool = sqlx::query_scalar(
        "SELECT verified_eof FROM edda_ingestion.broad_scan_run WHERE id=$1::text::uuid",
    )
    .bind(failed.id.to_string())
    .fetch_one(&mut db)
    .await?;
    ensure!(!eof);
    let complete:i64=sqlx::query_scalar("SELECT count(*) FROM edda_catalog.source_system_coverage c JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE a.source_sha256=$1 AND c.status='complete'").bind(&sha).fetch_one(&mut db).await?;
    ensure!(complete == 0);
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "actual BroadScan failed physical observation remains invalid outside rolled-back merge/checkpoint transaction"]
async fn failed_measurement_does_not_restore_an_old_usable_observation() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    let resource = setup(&mut db).await?;
    let input = resource.policy.source_root.join("artifact.json");
    let sha = source(&input, &[row(1, 0.0), row(2, 0.0), row(3, 0.0)], false)?;
    edda_ingestion::observe_resources(&mut db).await?;
    sqlx::raw_sql("CREATE FUNCTION edda_ingestion.pause_broad_checkpoint() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_catalog.pg_sleep(1);RETURN NEW;END $$;CREATE TRIGGER pause_broad_checkpoint BEFORE UPDATE ON edda_ingestion.broad_scan_run FOR EACH ROW WHEN (OLD.committed_records=0 AND NEW.committed_records>0) EXECUTE FUNCTION edda_ingestion.pause_broad_checkpoint();").execute(&mut db).await?;
    let output = resource.policy.source_root.join("report");
    let stage = resource.policy.staging_root.join("scan");
    let mut child = command(database.name(), &input, &sha, &output, &stage).spawn()?;
    tokio::time::timeout(Duration::from_secs(6),async {loop {
        let paused:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity WHERE datname=current_database() AND application_name='edda-acquisition' AND wait_event='PgSleep' AND query LIKE '%broad_scan_run SET committed_records%')").fetch_one(&mut db).await?;
        if paused {break;}tokio::time::sleep(Duration::from_millis(10)).await;
    }Ok::<_,anyhow::Error>(())}).await??;
    std::os::unix::fs::symlink(
        &resource.policy.staging_root,
        resource.policy.source_root.join("unsupported-link"),
    )?;
    let status = tokio::time::timeout(Duration::from_secs(8), child.wait()).await??;
    ensure!(!status.success());
    let current = latest(&mut db).await?;
    let valid: bool =
        sqlx::query_scalar("SELECT valid FROM edda_ingestion.resource_observation WHERE singleton")
            .fetch_one(&mut db)
            .await?;
    ensure!(
        !valid
            && current.progress.committed_records == 1
            && body_addresses(&mut db).await?.len() == 1
            && !stage.exists()
            && !output.exists()
    );
    Ok(())
}
