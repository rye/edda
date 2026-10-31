#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_runtime::{CommanderCapability, configure_commander_profile, verify_commander_service};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{
    Connection, PgConnection,
    postgres::{PgConnectOptions, PgSslMode},
};
use std::{fs, io::Write, path::Path, time::Duration};
fn directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)?;
    Ok(())
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
fn profile() -> Result<CommanderProfile> {
    Ok(CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic")?,
        collector_id: CollectorId::new("fixture")?,
        stream_id: "fixture-stream".into(),
        max_history_records: 2000,
        max_raw_bytes: 8388608,
        max_archive_bytes: 16777216,
        max_artifacts: 100,
        checkpoint: CheckpointBounds {
            max_bytes: 1048576,
            max_material_items_per_category: 512,
            max_material_name_bytes: 128,
            max_exploration_systems: 128,
            max_exploration_bodies_per_system: 128,
            max_warning_codes: 64,
        },
    })
}
fn record(sequence: u64) -> StoredRecord {
    let file_id = "fixture\0file".to_owned();
    let byte_offset = sequence.checked_mul(4096).unwrap_or(0);
    let raw_line = format!(
        "{}\n",
        json!({"event":"Location","StarPos":[sequence,2,3],"SystemAddress":u64::MAX})
    );
    StoredRecord {
        record: JournalRecord {
            sequence,
            event_id: event_id(&file_id, byte_offset, &raw_line),
            file_id,
            byte_offset,
            raw_line,
        },
        received_at_unix: 100,
    }
}
#[tokio::test]
#[ignore = "worker used only by owned fixture process failure proof"]
async fn receipt_crash_worker() -> Result<()> {
    let Ok(root) = std::env::var("EDDA_RECEIPT_ROOT") else {
        return Ok(());
    };
    let socket = std::env::var("EDDA_RECEIPT_SOCKET")?;
    let database = std::env::var("EDDA_RECEIPT_DATABASE")?;
    let login = std::env::var("EDDA_RECEIPT_LOGIN")?;
    let options = PgConnectOptions::new_without_pgpass()
        .host(&socket)
        .socket(&socket)
        .port(55432)
        .username(&login)
        .password("")
        .database(&database)
        .ssl_mode(PgSslMode::Disable)
        .options([
            ("search_path", "pg_catalog,public"),
            ("statement_timeout", "5000"),
            ("lock_timeout", "500"),
        ]);
    let mut db = PgConnection::connect_with(&options).await?;
    verify_commander_service(&mut db, CommanderCapability::Ingest).await?;
    let marker: ApiAuthority =
        serde_json::from_slice(&fs::read(Path::new(&root).join(".commander-authority"))?)?;
    let archive = OnlineArchive::open(&mut db, Path::new(&root), &marker).await?;
    let sequence = std::env::var("EDDA_RECEIPT_SEQUENCE")?.parse()?;
    let stop = std::env::var("EDDA_RECEIPT_STAGE")?;
    archive
        .append_with_hook(&mut db, &[record(sequence)], |stage| {
            if format!("{stage:?}") == stop {
                std::process::exit(47)
            }
            Ok(())
        })
        .await?;
    anyhow::bail!("worker did not reach requested durable stage")
}
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL actual-login receipt-intent/owned-child crash recovery proof"]
async fn receipt_intents_recover_without_history_scan_and_exact_extents_do_not_wait_for_reduction()
-> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    let profile = profile()?;
    let roles = CommanderRoles::with_prefix(database.name());
    configure_commander_profile(&mut admin, &profile, &roles).await?;
    let login = format!("{}_online", database.name());
    sqlx::raw_sql(&format!("CREATE ROLE {login} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;GRANT {} TO {login}",roles.ingest)).execute(&mut admin).await?;
    let mut writer = PgConnection::connect_with(&database.options().username(&login)).await?;
    verify_commander_service(&mut writer, CommanderCapability::Ingest).await?;
    let root = cluster.root().join("raw");
    directory(&root)?;
    directory(&root.join("records"))?;
    directory(&root.join("batches"))?;
    write(&root.join("store.lock"), b"")?;
    write(
        &root.join("enrollment.json"),
        br#"{"collector_id":"fixture","stream_id":"fixture-stream"}"#,
    )?;
    bootstrap_archive(&mut admin, &root, 60).await?;
    let generation = new_generation(&mut admin, 1, 1).await?;
    replay_generation(&mut admin, &root, generation, 60).await?;
    activate_runtime_generation(&mut admin, generation, None).await?;
    let authority = prepare_api(&mut admin, &root, 60).await?;
    ensure!(
        prepare_api(&mut admin, &root, 60).await? == authority,
        "explicit retry changed immutable authority"
    );
    let mut next = 1;
    for stage in [
        ReceiptStage::Prepared,
        ReceiptStage::IntentSynced,
        ReceiptStage::RawSynced,
        ReceiptStage::SqlCommitted,
        ReceiptStage::IntentCleared,
    ] {
        let output = tokio::time::timeout(
            Duration::from_secs(10),
            tokio::process::Command::new(std::env::current_exe()?)
                .args([
                    "--ignored",
                    "--exact",
                    "receipt_crash_worker",
                    "--nocapture",
                ])
                .env_clear()
                .env("EDDA_RECEIPT_ROOT", &root)
                .env("EDDA_RECEIPT_SOCKET", cluster.socket_dir())
                .env("EDDA_RECEIPT_DATABASE", database.name())
                .env("EDDA_RECEIPT_LOGIN", &login)
                .env("EDDA_RECEIPT_SEQUENCE", next.to_string())
                .env("EDDA_RECEIPT_STAGE", format!("{stage:?}"))
                .kill_on_drop(true)
                .output(),
        )
        .await??;
        ensure!(
            output.status.code() == Some(47),
            "owned worker failed before stage {stage:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let status = receipt_status(&mut writer).await?;
        let pending = matches!(
            stage,
            ReceiptStage::Prepared | ReceiptStage::IntentSynced | ReceiptStage::RawSynced
        );
        ensure!(
            status["pending"].is_null() != pending,
            "pending state differs at {stage:?}"
        );
        if pending {
            let incomplete: bool =
                sqlx::query_scalar("SELECT transport_gap FROM edda_commander.active_interest")
                    .fetch_one(&mut admin)
                    .await?;
            ensure!(incomplete, "minimum interest hid prepared uncertainty");
        }
        let archive = OnlineArchive::open(&mut writer, &root, &authority).await?;
        ensure!(
            OnlineArchive::open(&mut writer, &root, &authority)
                .await
                .is_err(),
            "second writer acquired same archive"
        );
        let recovered = archive.recover(&mut writer).await?;
        let committed = matches!(
            stage,
            ReceiptStage::RawSynced | ReceiptStage::SqlCommitted | ReceiptStage::IntentCleared
        );
        ensure!(
            recovered["status"]
                == if committed {
                    if stage == ReceiptStage::RawSynced {
                        "recovered_committed"
                    } else if stage == ReceiptStage::SqlCommitted {
                        "confirmed_committed"
                    } else {
                        "clean"
                    }
                } else {
                    "aborted_unpublished"
                },
            "wrong recovery result {recovered}"
        );
        ensure!(
            receipt_status(&mut writer).await?["pending"].is_null()
                && !root.join(".commander-receipt-intent").exists(),
            "recovery left pending uncertainty"
        );
        if committed {
            next += 1;
        }
        archive.close(&mut writer).await?;
    }
    let archive = OnlineArchive::open(&mut writer, &root, &authority).await?;
    ensure!(next == 4, "stage receipts were lost or counted twice");
    // Add a contiguous suffix before its first missing record. Exact interval
    // closure bridges >256 facts immediately; hashing/reduction stays bounded.
    let suffix = (5..=600).map(record).collect::<Vec<_>>();
    for chunk in suffix.chunks(256) {
        archive.append(&mut writer, chunk).await?;
    }
    ensure!(
        receipt_status(&mut writer).await?["receipt_through"] == "3",
        "sparse receipt falsely closed gap"
    );
    archive.append(&mut writer, &[record(4)]).await?;
    let status = receipt_status(&mut writer).await?;
    ensure!(
        status["receipt_through"] == "600" && status["hashed_through"] == "0",
        "exact receipt waited for unbounded hash/reducer work"
    );
    ensure!(
        archive.append(&mut writer, &[record(4)]).await.is_err(),
        "duplicate raw artifact accepted instead of receipt lookup"
    );
    let old = lookup_receipts(&mut writer, &[4, 600]).await?;
    ensure!(
        old.len() == 2 && old[0].received_at_unix == "100",
        "duplicate receipt lookup lost stored receipt time"
    );
    let count_before: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_commander.raw_index")
        .fetch_one(&mut admin)
        .await?;
    for _ in 0..4 {
        archive.tick(&mut writer).await?;
    }
    let context = read_runtime_context(&mut writer, &profile.checkpoint)
        .await?
        .context("checkpoint missing")?;
    ensure!(
        context.projection.processed_through == 600
            && !context.transport_gap
            && context
                .projection
                .confirmed_location
                .as_ref()
                .context("location missing")?
                .system_address
                .as_deref()
                == Some("18446744073709551615"),
        "bounded reducer did not converge"
    );
    ensure!(
        count_before == 600
            && sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_commander.raw_index")
                .fetch_one(&mut admin)
                .await?
                == 600,
        "recovery/reduction duplicated raw facts"
    );
    let descriptor = json!({"kind":"batch","key":format!("{}.json",uuid::Uuid::new_v4()),"sha256":"0".repeat(64),"bytes":100,"records":1});
    let metadata = vec![record_metadata(&record(601), 0)?];
    ensure!(
        index_artifact(
            &mut writer,
            &serde_json::from_value(descriptor.clone())?,
            &metadata
        )
        .await
        .is_err(),
        "online writer bypassed receipt intent through old index port"
    );
    ensure!(
        sqlx::query_scalar::<_, Value>("SELECT edda_commander.receipt_status()")
            .fetch_one(&mut writer)
            .await?
            .get("pending")
            .is_some(),
        "writer lost closed status port"
    );
    sqlx::query("SET synchronous_commit=off")
        .execute(&mut writer)
        .await?;
    ensure!(
        sqlx::query_scalar::<_, Value>(
            "SELECT edda_commander.prepare_receipt($1::text::uuid,$2::text::uuid,$3,$4)"
        )
        .bind(authority.authority_id.to_string())
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(descriptor)
        .bind(serde_json::to_value(&metadata)?)
        .fetch_one(&mut writer)
        .await
        .is_err(),
        "asynchronous receipt commit was accepted"
    );
    sqlx::query("SET synchronous_commit=on")
        .execute(&mut writer)
        .await?;
    // A corrupt artifact is retained with both intents; no retry may certify,
    // replace or remove it. Restoring the exact original bytes permits recovery.
    ensure!(
        archive
            .append_with_hook(&mut writer, &[record(601)], |stage| {
                ensure!(
                    stage != ReceiptStage::RawSynced,
                    "injected stop after raw sync"
                );
                Ok(())
            })
            .await
            .is_err(),
        "injected raw boundary did not stop"
    );
    let intent: Value = serde_json::from_slice(&fs::read(root.join(".commander-receipt-intent"))?)?;
    let pending_path = root.join("batches").join(
        intent["artifact"]["key"]
            .as_str()
            .context("pending artifact missing")?,
    );
    let original = fs::read(&pending_path)?;
    fs::write(&pending_path, b"corrupt immutable raw")?;
    ensure!(
        archive.recover(&mut writer).await.is_err()
            && fs::read(&pending_path)? == b"corrupt immutable raw"
            && receipt_status(&mut writer).await?["pending"].is_object(),
        "corrupt raw was silently certified or discarded"
    );
    fs::write(&pending_path, &original)?;
    ensure!(
        archive.recover(&mut writer).await?["status"] == "recovered_committed",
        "exact raw repair did not recover"
    );
    // Scoped callers cannot supply interval endpoints or mutate recovery facts.
    ensure!(
        sqlx::query("INSERT INTO edda_commander.receipt_extent VALUES(602,1000000)")
            .execute(&mut writer)
            .await
            .is_err(),
        "writer forged receipt extent"
    );
    ensure!(
        sqlx::query("DELETE FROM edda_commander.pending_receipt")
            .execute(&mut writer)
            .await
            .is_err(),
        "writer discarded recovery uncertainty directly"
    );
    // Interrupted prepublication bytes are retained and block further work.
    // An unacknowledged preparation is aborted only when both final and
    // deterministic scratch raw entries are absent.
    ensure!(
        archive
            .append_with_hook(&mut writer, &[record(602)], |stage| {
                ensure!(
                    stage != ReceiptStage::Prepared,
                    "owned stop after SQL prepare"
                );
                Ok(())
            })
            .await
            .is_err()
    );
    let status = receipt_status(&mut writer).await?;
    let key = status["pending"]["artifact"]["key"]
        .as_str()
        .context("pending key missing")?;
    let scratch = root.join("batches").join(format!(".{key}.pending"));
    write(&scratch, b"owned partial raw bytes")?;
    ensure!(
        archive.recover(&mut writer).await.is_err()
            && fs::read(&scratch)? == b"owned partial raw bytes"
            && receipt_status(&mut writer).await?["pending"].is_object(),
        "unfinished raw scratch discarded or permitted new acquisition"
    );
    archive.close(&mut writer).await?;
    let clone = cluster.root().join("copied-raw");
    directory(&clone)?;
    for folder in ["records", "batches"] {
        directory(&clone.join(folder))?;
        for entry in fs::read_dir(root.join(folder))? {
            let entry = entry?;
            fs::copy(entry.path(), clone.join(folder).join(entry.file_name()))?;
        }
    }
    for name in ["store.lock", "enrollment.json", ".commander-authority"] {
        fs::copy(root.join(name), clone.join(name))?;
    }
    ensure!(
        OnlineArchive::open(&mut writer, &clone, &authority)
            .await
            .is_err(),
        "stale copied archive took over SQL authority after old session released"
    );
    let complete: bool = sqlx::query_scalar(
        "SELECT bootstrap_complete FROM edda_commander.progress WHERE singleton",
    )
    .fetch_one(&mut admin)
    .await?;
    ensure!(
        prepare_api(&mut admin, &clone, 60).await.is_err()
            && sqlx::query_scalar::<_, bool>(
                "SELECT bootstrap_complete FROM edda_commander.progress WHERE singleton"
            )
            .fetch_one(&mut admin)
            .await?
                == complete,
        "copied archive mutated bootstrap authority before physical refusal"
    );
    // SQL can validate metadata/identity/bounds, not authenticate actual files;
    // trusted scoped private writer remains responsible for filesystem proof.
    cluster.assert_storage_bound()?;
    Ok(())
}
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL failed authority preparation/private marker proof"]
async fn failed_authority_binding_leaves_an_immutable_legacy_refusal_marker() -> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    let profile = profile()?;
    configure_commander_profile(
        &mut admin,
        &profile,
        &CommanderRoles::with_prefix(database.name()),
    )
    .await?;
    let root = cluster.root().join("raw");
    directory(&root)?;
    directory(&root.join("records"))?;
    directory(&root.join("batches"))?;
    write(&root.join("store.lock"), b"")?;
    write(
        &root.join("enrollment.json"),
        br#"{"collector_id":"fixture","stream_id":"fixture-stream"}"#,
    )?;
    bootstrap_archive(&mut admin, &root, 60).await?;
    let generation = new_generation(&mut admin, 1, 1).await?;
    replay_generation(&mut admin, &root, generation, 60).await?;
    activate_runtime_generation(&mut admin, generation, None).await?;
    sqlx::raw_sql("CREATE FUNCTION public.refuse_authority() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'owned fixture bind failure';END $$;CREATE TRIGGER refuse_authority BEFORE INSERT ON edda_commander.api_authority FOR EACH ROW EXECUTE FUNCTION public.refuse_authority()").execute(&mut admin).await?;
    ensure!(
        prepare_api(&mut admin, &root, 60).await.is_err(),
        "injected bind failure was ignored"
    );
    let path = root.join(".commander-authority");
    let bytes = fs::read(&path)?;
    let marker: ApiAuthority = serde_json::from_slice(&bytes)?;
    ensure!(
        receipt_status(&mut admin).await?["authority_id"].is_null(),
        "failed binding committed SQL authority"
    );
    use std::os::unix::fs::PermissionsExt;
    ensure!(
        fs::metadata(&path)?.permissions().mode() & 0o077 == 0,
        "authority marker is not private"
    );
    sqlx::query("DROP TRIGGER refuse_authority ON edda_commander.api_authority")
        .execute(&mut admin)
        .await?;
    ensure!(
        prepare_api(&mut admin, &root, 60).await? == marker && fs::read(&path)? == bytes,
        "explicit retry changed authority or marker"
    );
    let wrong = ApiAuthority {
        generation_id: uuid::Uuid::new_v4(),
        ..marker.clone()
    };
    fs::write(&path, serde_json::to_vec(&wrong)?)?;
    ensure!(
        prepare_api(&mut admin, &root, 60).await.is_err()
            && serde_json::from_slice::<Value>(&fs::read(&path)?)? == serde_json::to_value(&wrong)?,
        "conflicting authority marker overwritten"
    );
    fs::write(&path, &bytes)?;
    write(&root.join(".restore-incomplete"), b"owned failed restore")?;
    ensure!(
        OnlineArchive::open(&mut admin, &root, &marker)
            .await
            .is_err()
            && root.join(".restore-incomplete").exists(),
        "incomplete restore marker ignored"
    );
    Ok(())
}
