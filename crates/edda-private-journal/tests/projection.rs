//! SQL/CLI/follow parity for the former Python private-projection harness.
mod support;
use anyhow::{Result, ensure};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};
use std::{path::Path, process::Stdio, time::Duration};
use support::{Archive, Temp, private_write, raw_record, record};
use tokio::process::Command;

fn command(binary: &Path, database: &str) -> Command {
    let mut command = Command::new(binary);
    command.args(["--database", database]);
    command
}
async fn project(binary: &Path, database: &str, archive: &Archive, success: bool) -> Result<Value> {
    let mut command = command(binary, database);
    command
        .arg("project")
        .arg("--archive-dir")
        .arg(&archive.path)
        .args(["--batch-size", "256"]);
    let output = support::run(command, success).await?;
    if success {
        Ok(serde_json::from_slice(&output.stdout)?)
    } else {
        Ok(json!({"stderr":String::from_utf8_lossy(&output.stderr)}))
    }
}
async fn cursor(db: &mut PgConnection, archive: &Archive) -> Result<String> {
    Ok(sqlx::query_scalar("SELECT projected_through::text FROM edda_private.journal_stream WHERE collector_id=$1 AND stream_id=$2").bind(&archive.collector).bind(&archive.stream).fetch_optional(db).await?.unwrap_or_else(||"0".into()))
}
async fn count(db: &mut PgConnection) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT count(*) FROM edda_private.journal_event")
            .fetch_one(db)
            .await?,
    )
}
async fn check_cursor(
    db: &mut PgConnection,
    archive: &Archive,
    expected: &str,
    rows: i64,
) -> Result<()> {
    ensure!(
        cursor(db, archive).await? == expected && count(db).await? == rows,
        "private facts/checkpoint changed unexpectedly"
    );
    Ok(())
}

async fn exercise(database: &TestDatabase) -> Result<()> {
    let temp = Temp::new("private-projection-rust")?;
    let binary = support::binary("edda-journal-projector").await?;
    let mut db = database.connect().await?;
    for _ in 0..2 {
        let mut migrate = command(&binary, database.name());
        migrate.arg("migrate");
        support::run(migrate, true).await?;
    }
    let collector = format!("synthetic-{}", uuid::Uuid::new_v4().simple());
    let stream = uuid::Uuid::new_v4().to_string();
    let archive = Archive::new(&temp.0, "archive", &collector, &stream)?;
    let entries=[
        raw_record(1,"{\"event\":\"Location\",\"timestamp\":\"2001-01-01T00:00:00Z\",\"SystemAddress\":18446744073709551615,\"StarSystem\":\"Synthetic Private Origin\",\"StarPos\":[0,0,0]}\r\n".into()),
        record(2,json!({"event":"Materials","Raw":[{"Name":"polonium","Count":12}],"Manufactured":[],"Encoded":[]})),
        record(3,json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":3})),
        record(4,json!({"event":"StartJump","StarSystem":"Planned Only","SystemAddress":999})),
        raw_record(5,"not-json\n".into()),
    ];
    archive.legacy(&entries[0])?;
    archive.batch(&[entries[1].clone(), entries[3].clone()])?;
    let hashes = archive.hashes()?;
    let first = project(&binary, database.name(), &archive, true).await?;
    ensure!(first["projected_through"] == "2" && first["waiting_for_sequence"] == "3");
    check_cursor(&mut db, &archive, "2", 2).await?;
    let again = project(&binary, database.name(), &archive, true).await?;
    ensure!(
        again["inserted"] == 0 && again["verified_existing"] == 2 && archive.hashes()? == hashes
    );
    check_cursor(&mut db, &archive, "2", 2).await?;
    archive.batch(&[entries[2].clone()])?;
    project(&binary, database.name(), &archive, true).await?;
    check_cursor(&mut db, &archive, "4", 4).await?;
    let address: String = sqlx::query_scalar(
        "SELECT payload->>'SystemAddress' FROM edda_private.journal_event WHERE source_sequence=1",
    )
    .fetch_one(&mut db)
    .await?;
    ensure!(address == "18446744073709551615");
    let delta:String=sqlx::query_scalar("SELECT payload->>'Count' FROM edda_private.journal_event WHERE event_kind='MaterialCollected'").fetch_one(&mut db).await?;
    ensure!(delta == "3");
    let before = std::fs::read(archive.legacy_path(1))?;
    archive.legacy(&record(1,json!({"event":"Location","StarSystem":"Conflicting Rewrite","SystemAddress":42,"StarPos":[500,0,0]})))?;
    project(&binary, database.name(), &archive, false).await?;
    check_cursor(&mut db, &archive, "4", 4).await?;
    private_write(&archive.legacy_path(1), &before)?;
    archive.batch(&[entries[4].clone()])?;
    project(&binary, database.name(), &archive, true).await?;
    check_cursor(&mut db, &archive, "5", 5).await?;
    let malformed:(String,bool)=sqlx::query_as("SELECT parse_status,payload IS NULL FROM edda_private.journal_event WHERE source_sequence=5").fetch_one(&mut db).await?;
    ensure!(malformed == ("malformed_json".into(), true));
    project(&binary, database.name(), &archive, true).await?;
    check_cursor(&mut db, &archive, "5", 5).await?;

    // Real follow loop sees a newly atomically published source batch. Its
    // database checkpoint, not stdout timing or SSE, is the authoritative proof.
    let mut following = command(&binary, database.name());
    following
        .arg("project")
        .arg("--archive-dir")
        .arg(&archive.path)
        .args(["--batch-size", "256", "--follow", "--poll-seconds", "1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut follow = following.spawn()?;
    let moved = record(
        6,
        json!({"event":"FSDJump","timestamp":"2026-01-01T00:00:00Z","SystemAddress":88,"StarSystem":"Synthetic Private Arrival","StarPos":[1000,0,0]}),
    );
    archive.batch(std::slice::from_ref(&moved))?;
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            ensure!(
                follow.try_wait()?.is_none(),
                "projector follow exited before new durable facts"
            );
            if cursor(&mut db, &archive).await? == "6" {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    follow.start_kill()?;
    tokio::time::timeout(Duration::from_secs(5), follow.wait()).await??;
    project(&binary, database.name(), &archive, true).await?;
    check_cursor(&mut db, &archive, "6", 6).await?;
    let deltas: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM edda_private.journal_event WHERE event_kind='MaterialCollected'",
    )
    .fetch_one(&mut db)
    .await?;
    ensure!(deltas == 1);

    let special = vec![
        record(7, json!({"event":"SyntheticFuture","value":"\0"})),
        raw_record(8, "invalid-actual-nul:\0\n".into()),
        raw_record(
            9,
            "{\"event\":\"SyntheticFuture\",\"huge\":1e1000000}\n".into(),
        ),
    ];
    archive.batch(&special)?;
    project(&binary, database.name(), &archive, true).await?;
    check_cursor(&mut db, &archive, "9", 9).await?;
    for stored in entries
        .iter()
        .chain(std::iter::once(&moved))
        .chain(special.iter())
    {
        let bytes:Vec<u8>=sqlx::query_scalar("SELECT raw_bytes FROM edda_private.journal_event WHERE collector_id=$1 AND stream_id=$2 AND source_sequence=($3::text)::numeric").bind(&collector).bind(&stream).bind(stored.record.sequence.to_string()).fetch_one(&mut db).await?;
        ensure!(
            bytes == stored.record.raw_line.as_bytes(),
            "SQL raw bytes changed"
        );
    }
    let nul:(bool,String)=sqlx::query_as("SELECT raw_line IS NULL,parse_status FROM edda_private.journal_event WHERE source_sequence=8").fetch_one(&mut db).await?;
    ensure!(nul == (true, "malformed_json".into()));
    let valid_nul: bool = sqlx::query_scalar(
        "SELECT payload IS NOT NULL FROM edda_private.journal_event WHERE source_sequence=7",
    )
    .fetch_one(&mut db)
    .await?;
    ensure!(valid_nul);
    let huge:bool=sqlx::query_scalar("SELECT payload::text LIKE '%1e1000000%' FROM edda_private.journal_event WHERE source_sequence=9").fetch_one(&mut db).await?;
    ensure!(huge);
    let mut status = command(&binary, database.name());
    status.args([
        "status",
        "--collector-id",
        &collector,
        "--stream-id",
        &stream,
    ]);
    let output = support::run(status, true).await?;
    let status: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(status["projected_through"] == "9");

    let other = Archive::new(
        &temp.0,
        "other-stream",
        &collector,
        &uuid::Uuid::new_v4().to_string(),
    )?;
    other.legacy(&entries[0])?;
    project(&binary, database.name(), &other, true).await?;
    check_cursor(&mut db, &archive, "9", 10).await?;
    ensure!(cursor(&mut db, &other).await? == "1");
    let mut invalid = record(11, json!({"event":"SyntheticFuture"}));
    invalid.record.event_id = "0".repeat(64);
    let bad = archive.batch(&[record(10, json!({"event":"SyntheticFuture"})), invalid])?;
    project(&binary, database.name(), &archive, false).await?;
    check_cursor(&mut db, &archive, "9", 10).await?;
    std::fs::remove_file(bad)?;
    project(&binary, database.name(), &archive, true).await?;
    check_cursor(&mut db, &archive, "9", 10).await?;
    archive.batch(&[
        record(10, json!({"event":"SyntheticFuture"})),
        record(11, json!({"event":"SyntheticFuture"})),
    ])?;
    sqlx::query("ALTER TABLE edda_private.journal_event ADD CONSTRAINT synthetic_projection_failure CHECK(source_sequence<>11)").execute(&mut db).await?;
    let failure = project(&binary, database.name(), &archive, false).await?;
    ensure!(
        failure["stderr"]
            .as_str()
            .unwrap()
            .contains("synthetic_projection_failure")
    );
    check_cursor(&mut db, &archive, "9", 10).await?;
    sqlx::query(
        "ALTER TABLE edda_private.journal_event DROP CONSTRAINT synthetic_projection_failure",
    )
    .execute(&mut db)
    .await?;
    let hashes = archive.hashes()?;
    project(&binary, database.name(), &archive, true).await?;
    check_cursor(&mut db, &archive, "11", 12).await?;
    ensure!(archive.hashes()? == hashes);
    let rows = sqlx::query("SELECT collector_id,stream_id FROM edda_private.journal_stream")
        .fetch_all(&mut db)
        .await?;
    ensure!(
        rows.len() == 2
            && rows
                .iter()
                .all(|r| r.get::<String, _>("collector_id") == collector)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL raw mirror, real projector CLI/follow, source integrity and atomic checkpoint proof"]
async fn raw_mirror_cli_preserves_facts_and_checkpoints_through_replay_follow_and_failure()
-> Result<()> {
    let database = TestDatabase::create().await?;
    let result = exercise(&database).await;
    if std::env::var("EDDA_KEEP_PRIVATE_TEST_DATABASE").as_deref() == Ok("1") {
        eprintln!(
            "Retained only this newly created synthetic database for debugging: {}",
            database.name()
        );
        std::mem::forget(database);
    }
    result
}
