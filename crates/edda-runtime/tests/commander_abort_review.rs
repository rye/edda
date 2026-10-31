//! Independent terminal-lineage negative proof; owned SQL and synthetic raw only.
#![cfg(unix)]
#[path = "../../edda-private-journal/tests/support/mod.rs"]
mod private;
use anyhow::{Context, Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_runtime::{
    commander_abort_building_generations, commander_plan_generation_abort,
    commander_setup_generation_abort, commander_setup_generation_lifecycle,
};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{fs, os::unix::fs::PermissionsExt};
use uuid::Uuid;

async fn contents(db: &mut PgConnection) -> Result<Value> {
    let mut body = serde_json::Map::new();
    for table in [
        "generation",
        "checkpoint",
        "api_authority",
        "progress",
        "raw_index",
        "artifact",
        "receipt_extent",
        "generation_policy",
        "active_interest",
    ] {
        let rows: Vec<Value> = sqlx::query_scalar(&format!("SELECT pg_catalog.to_jsonb(t) FROM edda_commander.{table} t ORDER BY pg_catalog.to_jsonb(t)::pg_catalog.text"))
            .fetch_all(&mut *db).await?;
        body.insert(table.into(), json!(rows));
    }
    Ok(Value::Object(body))
}
async fn refused(db: &mut PgConnection, sql: &str, id: Uuid, message: &str) -> Result<()> {
    let error = sqlx::query(sql)
        .bind(id.to_string())
        .execute(db)
        .await
        .err()
        .context("terminal-lineage mutation unexpectedly succeeded")?;
    ensure!(
        error
            .as_database_error()
            .is_some_and(|e| e.message().contains(message)),
        "mutation was refused outside the intended terminal-lineage guard"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "owned isolated31 terminal empty/partial checkpoint insertion, proof rewrite and deletion refusal"]
async fn terminal_abort_cannot_gain_a_checkpoint_or_rewrite_retained_proof() -> Result<()> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    let profile = CommanderProfile {
        profile_id: Uuid::new_v4(),
        commander_id: CommanderId::new("abort-review")?,
        collector_id: CollectorId::new("abort-review")?,
        stream_id: "abort-review-stream".into(),
        max_history_records: 100,
        max_raw_bytes: 1048576,
        max_archive_bytes: 2097152,
        max_artifacts: 100,
        checkpoint: CheckpointBounds {
            max_bytes: 8192,
            max_material_items_per_category: 8,
            max_material_name_bytes: 64,
            max_exploration_systems: 8,
            max_exploration_bodies_per_system: 8,
            max_warning_codes: 8,
        },
    };
    edda_runtime::configure_commander_profile(
        &mut db,
        &profile,
        &CommanderRoles::with_prefix(database.name()),
    )
    .await?;
    let raw = private::Archive::new(
        cluster.root(),
        "abort-review-raw",
        "abort-review",
        "abort-review-stream",
    )?;
    for path in [
        &raw.path,
        &raw.path.join("records"),
        &raw.path.join("batches"),
    ] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    private::private_write(&raw.path.join("store.lock"), b"")?;
    let first = private::record(
        1,
        json!({"event":"Location","SystemAddress":42,"StarPos":[1,2,3],"timestamp":"2000-01-01T00:00:00Z"}),
    );
    raw.legacy(&first)?;
    raw.legacy(&private::record(
        2,
        json!({"event":"Materials","Raw":[],"Encoded":[],"Manufactured":[]}),
    ))?;
    bootstrap_archive(&mut db, &raw.path, 60).await?;
    let active = new_generation(&mut db, 1, 1).await?;
    replay_generation(&mut db, &raw.path, active, 60).await?;
    activate_runtime_generation(&mut db, active, None).await?;
    prepare_api(&mut db, &raw.path, 60).await?;
    let limits = RebindLimits {
        max_files: 100,
        max_records: 100,
        max_archive_bytes: 2097152,
        max_seconds: 60,
    };
    commander_setup_generation_lifecycle(&mut db, &raw.path, &limits).await?;
    commander_setup_generation_abort(&mut db, &raw.path, &limits).await?;
    let empty = new_generation(&mut db, 1, 1).await?;
    let partial = new_generation(&mut db, 1, 1).await?;
    let mut projection = Projection {
        parser_version: 1,
        ..Projection::default()
    };
    projection.apply_parsed(
        &serde_json::from_str::<Value>(&first.record.raw_line)?,
        &first,
    );
    projection.processed_through = 1;
    let prefix: String = sqlx::query_scalar(
        "SELECT prefix_sha256 FROM edda_commander.raw_index WHERE source_sequence=1",
    )
    .fetch_one(&mut db)
    .await?;
    save_projection(
        &mut db,
        partial,
        0,
        &prefix,
        &projection,
        &profile.checkpoint,
    )
    .await?;
    let plan =
        commander_plan_generation_abort(&mut db, &raw.path, &limits, &[empty, partial]).await?;
    commander_abort_building_generations(&mut db, &raw.path, &limits, &plan).await?;
    let before = contents(&mut db).await?;
    let raw_before = raw.hashes()?;
    let marker = fs::read(raw.path.join(".commander-authority"))?;
    // Hold944 so every negative reaches its terminal guard rather than failing
    // merely because the explicit operator session fence was absent.
    sqlx::query("SELECT pg_catalog.pg_advisory_lock(734781944::pg_catalog.int8)")
        .execute(&mut db)
        .await?;
    for (payload, bytes, expected) in [
        (
            "resident",
            "state_bytes",
            "terminal identities are not reusable builds",
        ),
        (
            "aborted",
            "NULL::bytea",
            "checkpoint payload is protected or terminal state differs",
        ),
    ] {
        let sql = format!(
            "INSERT INTO edda_commander.checkpoint(generation_id,processed_through,prefix_sha256,state_bytes,state_sha256,confirmed_position,observed_at,received_at_unix,updated_at,payload_state,state_bytes_length) SELECT $1::text::uuid,processed_through,prefix_sha256,{bytes},state_sha256,confirmed_position,observed_at,received_at_unix,updated_at,'{payload}',state_bytes_length FROM edda_commander.checkpoint WHERE generation_id='{active}'::uuid"
        );
        refused(&mut db, &sql, empty, expected).await?;
        ensure!(contents(&mut db).await? == before);
    }
    for change in [
        "processed_through=0,prefix_sha256=repeat('0',64)",
        "state_sha256=repeat('f',64)",
        "state_bytes_length=state_bytes_length+1",
        "confirmed_position=ARRAY[9.0,8.0,7.0]::float8[]",
        "observed_at='2001-01-01T00:00:00Z'",
        "received_at_unix=received_at_unix+1",
        "updated_at=updated_at+interval '1 second'",
    ] {
        refused(
            &mut db,
            &format!(
                "UPDATE edda_commander.checkpoint SET {change} WHERE generation_id=$1::text::uuid"
            ),
            partial,
            "discarding derived payload cannot alter checkpoint metadata",
        )
        .await?;
        ensure!(contents(&mut db).await? == before);
    }
    refused(&mut db, &format!("UPDATE edda_commander.checkpoint SET generation_id='{empty}'::uuid WHERE generation_id=$1::text::uuid"), partial,
        "checkpoint identity cannot be moved").await?;
    for id in [empty, partial] {
        for change in [
            "state='building'",
            "parser_version=parser_version+1",
            "created_at=created_at+interval '1 second'",
        ] {
            refused(
                &mut db,
                &format!("UPDATE edda_commander.generation SET {change} WHERE id=$1::text::uuid"),
                id,
                "generation identity/version or terminal state is immutable",
            )
            .await?;
        }
        refused(
            &mut db,
            "DELETE FROM edda_commander.generation WHERE id=$1::text::uuid",
            id,
            "generation identities and checkpoint metadata cannot be deleted",
        )
        .await?;
    }
    refused(
        &mut db,
        "DELETE FROM edda_commander.checkpoint WHERE generation_id=$1::text::uuid",
        partial,
        "generation identities and checkpoint metadata cannot be deleted",
    )
    .await?;
    save_projection(&mut db, empty, 0, &prefix, &projection, &profile.checkpoint)
        .await
        .err()
        .context("save port reused an empty aborted identity")?;
    ensure!(
        commander_abort_building_generations(&mut db, &raw.path, &limits, &plan).await?["status"]
            == "coalesced"
    );
    ensure!(
        sqlx::query_scalar::<_, bool>(
            "SELECT pg_catalog.pg_advisory_unlock(734781944::pg_catalog.int8)"
        )
        .fetch_one(&mut db)
        .await?
    );
    ensure!(
        contents(&mut db).await? == before
            && raw.hashes()? == raw_before
            && fs::read(raw.path.join(".commander-authority"))? == marker
    );
    let held = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(raw.path.join("store.lock"))?;
    held.try_lock()?;
    let snapshot =
        verify_backup_archive(&mut db, &raw.path, &held, 100, 100, 2097152, 60, None).await?;
    ensure!(snapshot.version == 3 && snapshot.aborted_generation_count == Some(2));
    for (key, value) in [
        ("version", json!(1)),
        ("version", json!(2)),
        ("aborted_generation_count", Value::Null),
        ("aborted_generation_count", json!(0)),
        ("aborted_generation_count", json!(u32::MAX)),
        ("resident_generation_count", json!(0)),
        ("resident_generation_count", Value::Null),
        ("pruned_checkpoint_count", json!(u32::MAX)),
        ("generation_policy", Value::Null),
    ] {
        let mut invalid = serde_json::to_value(&snapshot)?;
        invalid[key] = value;
        let invalid: BackupSnapshot = serde_json::from_value(invalid)?;
        ensure!(
            invalid.validate().is_err(),
            "v3 snapshot accepted inconsistent version/count/policy inventory"
        );
    }
    cluster.assert_storage_bound()?;
    Ok(())
}
