#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_runtime::{
    commander_configure_generation_policy, commander_generation_lifecycle_status,
    commander_plan_generation_reclaim, commander_reclaim_generation_checkpoints,
    commander_setup_generation_lifecycle, configure_commander_profile,
};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};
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
fn record(sequence: u64, event: Value) -> StoredRecord {
    let file_id = "private\0lifecycle".to_owned();
    let byte_offset = sequence * 4096;
    let raw_line = format!("{event}\n");
    StoredRecord {
        record: JournalRecord {
            sequence,
            event_id: event_id(&file_id, byte_offset, &raw_line),
            file_id,
            byte_offset,
            raw_line,
        },
        received_at_unix: 100 + sequence,
    }
}
#[tokio::test]
#[ignore = "explicit owned PostgreSQL lifecycle capacity, stale plan and protected identity proof"]
async fn explicit_checkpoint_reclamation_preserves_identity_and_cas_while_opening_only_derived_slots()
-> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    let profile = CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic")?,
        collector_id: CollectorId::new("lifecycle")?,
        stream_id: "lifecycle-stream".into(),
        max_history_records: 100,
        max_raw_bytes: 1048576,
        max_archive_bytes: 1048576,
        max_artifacts: 64,
        checkpoint: CheckpointBounds {
            max_bytes: 1048576,
            max_material_items_per_category: 32,
            max_material_name_bytes: 64,
            max_exploration_systems: 32,
            max_exploration_bodies_per_system: 32,
            max_warning_codes: 32,
        },
    };
    configure_commander_profile(
        &mut db,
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
        br#"{"collector_id":"lifecycle","stream_id":"lifecycle-stream"}"#,
    )?;
    for row in [
        record(
            1,
            json!({"event":"Location","SystemAddress":u64::MAX,"StarPos":[1,2,3]}),
        ),
        record(
            2,
            json!({"event":"Materials","Raw":[{"Name":"polonium","Count":13}],"Manufactured":[],"Encoded":[]}),
        ),
    ] {
        write(
            &root
                .join("records")
                .join(format!("{:020}.json", row.record.sequence)),
            &serde_json::to_vec(&row)?,
        )?;
    }
    bootstrap_archive(&mut db, &root, 60).await?;
    let mut generations = vec![];
    let mut active = None;
    for _ in 0..3 {
        let id = new_generation(&mut db, 1, 1).await?;
        replay_generation(&mut db, &root, id, 60).await?;
        activate_runtime_generation(&mut db, id, active).await?;
        active = Some(id);
        generations.push(id);
    }
    let authority = prepare_api(&mut db, &root, 60).await?;
    let marker = fs::read(root.join(".commander-authority"))?;
    let limits = RebindLimits {
        max_files: 64,
        max_records: 100,
        max_archive_bytes: 1048576,
        max_seconds: 60,
    };
    let policy = commander_setup_generation_lifecycle(&mut db, &root, &limits).await?;
    ensure!(
        !policy.configured
            && policy.revision == 0
            && policy.resident_limit == 4
            && policy.metadata_limit == 4
            && fs::read(root.join(".commander-authority"))? == marker,
        "setup changed legacy limits or authority"
    );
    let building = new_generation(&mut db, 1, 1).await?;
    ensure!(
        new_generation(&mut db, 1, 1).await.is_err(),
        "legacy4limit was silently expanded"
    );
    ensure!(sqlx::query("INSERT INTO edda_commander.generation VALUES($1::text::uuid,1,1,'building',pg_catalog.clock_timestamp())").bind(uuid::Uuid::new_v4().to_string()).execute(&mut db).await.is_err(),"direct SQL bypassed metadata/resident admission");
    let status = commander_generation_lifecycle_status(&mut db, &root, &limits).await?;
    let request = GenerationPolicyRequest {
        version: 1,
        fence: status.fence.clone(),
        resident_limit: 4,
        metadata_limit: 8,
    };
    let configured =
        commander_configure_generation_policy(&mut db, &root, &limits, &request).await?;
    ensure!(
        configured.configured && configured.revision == 1 && configured.metadata_limit == 8,
        "explicit policy not applied"
    );
    ensure!(
        commander_configure_generation_policy(&mut db, &root, &limits, &request)
            .await
            .is_err(),
        "stale policy CAS silently advanced revision"
    );
    ensure!(
        new_generation(&mut db, 1, 1).await.is_err(),
        "metadata budget expansion bypassed resident cap"
    );
    ensure!(
        commander_plan_generation_reclaim(&mut db, &root, &limits, &[building])
            .await
            .is_err()
            && commander_plan_generation_reclaim(
                &mut db,
                &root,
                &limits,
                &[authority.generation_id]
            )
            .await
            .is_err(),
        "building or active checkpoint became reclaimable"
    );
    let plan =
        commander_plan_generation_reclaim(&mut db, &root, &limits, &generations[..2]).await?;
    let old_meta:Value=sqlx::query_scalar("SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(c)-'state_bytes'-'payload_state' ORDER BY generation_id) FROM edda_commander.checkpoint c WHERE generation_id IN($1::text::uuid,$2::text::uuid)").bind(generations[0].to_string()).bind(generations[1].to_string()).fetch_one(&mut db).await?;
    let archive = OnlineArchive::open(&mut db, &root, &authority).await?;
    archive
        .append(
            &mut db,
            &[record(
                3,
                json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":2}),
            )],
        )
        .await?;
    archive.tick(&mut db).await?;
    archive.close(&mut db).await?;
    ensure!(
        commander_reclaim_generation_checkpoints(&mut db, &root, &limits, &plan)
            .await
            .is_err(),
        "active checkpoint change did not invalidate dry-run fence"
    );
    ensure!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM edda_commander.checkpoint WHERE payload_state='pruned'"
        )
        .fetch_one(&mut db)
        .await?
            == 0,
        "stale plan changed a payload"
    );
    let fresh =
        commander_plan_generation_reclaim(&mut db, &root, &limits, &generations[..2]).await?;
    let result = commander_reclaim_generation_checkpoints(&mut db, &root, &limits, &fresh).await?;
    ensure!(
        result["newly_pruned"] == 2 && result["physical_reclamation_estimate"].is_null(),
        "reclaim count or physical-space claim incorrect"
    );
    let retry = commander_reclaim_generation_checkpoints(&mut db, &root, &limits, &fresh).await?;
    ensure!(
        retry["status"] == "coalesced" && retry["newly_pruned"] == 0,
        "retry pruned twice"
    );
    let after_meta:Value=sqlx::query_scalar("SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(c)-'state_bytes'-'payload_state' ORDER BY generation_id) FROM edda_commander.checkpoint c WHERE generation_id IN($1::text::uuid,$2::text::uuid)").bind(generations[0].to_string()).bind(generations[1].to_string()).fetch_one(&mut db).await?;
    ensure!(
        after_meta == old_meta,
        "reclamation rewrote retained checkpoint metadata"
    );
    ensure!(
        read_generation(&mut db, generations[0]).await.is_err(),
        "pruned state silently became empty projection"
    );
    ensure!(
        sqlx::query(
            "UPDATE edda_commander.generation SET state='building' WHERE id=$1::text::uuid"
        )
        .bind(generations[0].to_string())
        .execute(&mut db)
        .await
        .is_err(),
        "pruned retired identity became a reusable build"
    );
    ensure!(
        sqlx::query("DELETE FROM edda_commander.checkpoint WHERE generation_id=$1::text::uuid")
            .bind(generations[0].to_string())
            .execute(&mut db)
            .await
            .is_err(),
        "checkpoint metadata identity was deleted"
    );
    ensure!(
        sqlx::query("DELETE FROM edda_commander.generation WHERE id=$1::text::uuid")
            .bind(generations[0].to_string())
            .execute(&mut db)
            .await
            .is_err(),
        "generation identity was deleted"
    );
    let extra = new_generation(&mut db, 1, 1).await?;
    ensure!(
        !generations.contains(&extra),
        "new slot reused retired identity"
    );
    let usage = generation_usage(&mut db).await?;
    ensure!(
        usage.total_metadata == 5
            && usage.resident_generations == 3
            && usage.pruned_checkpoints == 2,
        "only derived slots should reopen"
    );
    let context = read_runtime_context(&mut db, &profile.checkpoint)
        .await?
        .context("active checkpoint missing")?;
    ensure!(
        context.projection.material_inventory["Raw"]["polonium"] == 15
            && context.projection.processed_through == 3
            && context.received_through == 3,
        "reclaim changed active projection or receipt progress"
    );
    ensure!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edda_commander.raw_index")
            .fetch_one(&mut db)
            .await?
            == 3,
        "raw receipt facts were deleted"
    );
    cluster.assert_storage_bound()?;
    Ok(())
}
