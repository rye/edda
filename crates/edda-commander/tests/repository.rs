#![cfg(unix)]
use anyhow::{Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_test_support::IsolatedPostgres;
use sha2::{Digest, Sha256};
fn profile() -> Result<CommanderProfile> {
    Ok(CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic")?,
        collector_id: CollectorId::new("fixture")?,
        stream_id: "fixture-stream".into(),
        max_history_records: 100,
        max_raw_bytes: 1048576,
        max_archive_bytes: 2097152,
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
fn record(seq: u64) -> StoredRecord {
    let raw_line =
        "{\"event\":\"FutureOpaque\",\"literal_nul\":\"\\u0000\",\"huge\":184467440737095516160}\n"
            .to_string();
    let file_id = "fixture\0file".to_string();
    let byte_offset = seq * 4096;
    StoredRecord {
        record: JournalRecord {
            sequence: seq,
            event_id: event_id(&file_id, byte_offset, &raw_line),
            file_id,
            byte_offset,
            raw_line,
        },
        received_at_unix: 100,
    }
}
fn artifact(record: &StoredRecord) -> Result<ArtifactDescriptor> {
    let bytes = serde_json::to_vec(record)?;
    Ok(ArtifactDescriptor {
        kind: "legacy".into(),
        key: format!("{:020}.json", record.record.sequence),
        sha256: format!("{:x}", Sha256::digest(&bytes)),
        bytes: bytes.len() as u64,
        records: 1,
    })
}
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL bounded commander metadata/contiguous receipt proof"]
async fn metadata_is_private_bounded_immutable_and_never_a_raw_content_copy() -> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    migrate(&mut db).await?;
    migrate(&mut db).await?;
    let configured = profile()?;
    configure_profile(&mut db, &configured).await?;
    configure_profile(&mut db, &configured).await?;
    let mut changed = configured.clone();
    changed.stream_id = "replacement".into();
    ensure!(configure_profile(&mut db, &changed).await.is_err());
    let two = record(2);
    index_artifact(&mut db, &artifact(&two)?, &[record_metadata(&two, 0)?]).await?;
    ensure!(advance_receipt(&mut db, 256).await?["received_through"] == "0");
    let one = record(1);
    let descriptor = artifact(&one)?;
    let meta = record_metadata(&one, 0)?;
    index_artifact(&mut db, &descriptor, std::slice::from_ref(&meta)).await?;
    ensure!(index_artifact(&mut db, &descriptor, &[meta]).await?["duplicates"] == 1);
    let advanced = advance_receipt(&mut db, 1).await?;
    ensure!(advanced["received_through"] == "1" && advanced["transport_gap"] == true);
    ensure!(advance_receipt(&mut db, 256).await?["received_through"] == "2");
    let page = raw_page(&mut db, 0, 256).await?;
    let rows = page.as_array().unwrap();
    ensure!(
        rows.len() == 2
            && rows[0]["file_id_hex"].as_str().unwrap().contains("00")
            && rows[0]["prefix_sha256"] != rows[1]["prefix_sha256"]
    );
    let text = serde_json::to_string(&page)?;
    ensure!(
        !text.contains("FutureOpaque") && !text.contains("literal_nul") && !text.contains("huge")
    );
    let raw_columns:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid=a.attrelid JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_commander' AND a.attname IN ('raw_line','payload','raw_content'))").fetch_one(&mut db).await?;
    ensure!(!raw_columns);
    let mut conflict = descriptor.clone();
    conflict.sha256 = "f".repeat(64);
    ensure!(
        index_artifact(&mut db, &conflict, &[record_metadata(&one, 0)?])
            .await
            .is_err()
    );
    ensure!(advance_receipt(&mut db, 257).await.is_err());
    let generation = new_generation(&mut db, 1, 1).await?;
    let state = Projection {
        parser_version: 1,
        processed_through: 2,
        unknown_events: 2,
        ..Default::default()
    };
    let prefix = rows[1]["prefix_sha256"].as_str().unwrap();
    ensure!(
        save_projection(
            &mut db,
            generation,
            0,
            &"f".repeat(64),
            &state,
            &configured.checkpoint
        )
        .await
        .is_err()
    );
    ensure!(
        save_projection(
            &mut db,
            generation,
            0,
            prefix,
            &state,
            &configured.checkpoint
        )
        .await?["status"]
            == "checkpointed"
    );
    ensure!(
        save_projection(
            &mut db,
            generation,
            0,
            prefix,
            &state,
            &configured.checkpoint
        )
        .await?["status"]
            == "coalesced"
    );
    ensure!(
        activate_generation(&mut db, generation, None)
            .await
            .is_err(),
        "generation activated before explicit archive EOF"
    );
    sqlx::query("SELECT edda_commander.finish_bootstrap($1,$2)")
        .bind(2i64)
        .bind(i64::try_from(
            artifact(&one)?.bytes + artifact(&two)?.bytes,
        )?)
        .execute(&mut db)
        .await?;
    let first = activate_generation(&mut db, generation, None).await?;
    let corrected = new_generation(&mut db, 3, 1).await?;
    let corrected_state = Projection {
        parser_version: 3,
        ..state
    };
    save_projection(
        &mut db,
        corrected,
        0,
        prefix,
        &corrected_state,
        &configured.checkpoint,
    )
    .await?;
    ensure!(
        activate_generation(&mut db, corrected, None).await.is_err(),
        "activation CAS ignored the previous live generation"
    );
    let second = activate_generation(&mut db, corrected, Some(generation)).await?;
    ensure!(first["source_generation"] != second["source_generation"]);
    ensure!(read_generation(&mut db, generation).await?.unwrap().state == "retired");
    cluster.assert_storage_bound()?;
    Ok(())
}
