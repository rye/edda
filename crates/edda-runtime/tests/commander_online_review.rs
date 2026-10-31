//! Independent optional-authority review; owned cluster, synthetic raw only.
#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

fn profile() -> Result<CommanderProfile> {
    Ok(CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic-review")?,
        collector_id: CollectorId::new("review-collector")?,
        stream_id: "review-stream".into(),
        max_history_records: 1000,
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
    let file_id = "synthetic\0review-file".to_owned();
    let raw_line = format!(
        "{}\n",
        json!({"event":"Location","SystemAddress":sequence,"StarPos":[1,2,3]})
    );
    let byte_offset = sequence.checked_mul(4096).unwrap_or(0);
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
type Setup = (
    IsolatedPostgres,
    IsolatedDatabase,
    PgConnection,
    PgConnection,
    PathBuf,
    CommanderProfile,
    CommanderRoles,
    ApiAuthority,
);
async fn setup() -> Result<Setup> {
    setup_profile(profile()?).await
}
async fn setup_profile(profile: CommanderProfile) -> Result<Setup> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    let roles = CommanderRoles::with_prefix(database.name());
    edda_runtime::configure_commander_profile(&mut admin, &profile, &roles).await?;
    let login = format!("{}_review", database.name());
    sqlx::raw_sql(&format!("CREATE ROLE {login} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;GRANT {} TO {login}",roles.ingest)).execute(&mut admin).await?;
    let mut writer = PgConnection::connect_with(&database.options().username(&login)).await?;
    edda_runtime::verify_commander_service(&mut writer, edda_runtime::CommanderCapability::Ingest)
        .await?;
    let root = cluster.root().join("review-raw");
    directory(&root)?;
    directory(&root.join("records"))?;
    directory(&root.join("batches"))?;
    write(&root.join("store.lock"), b"")?;
    write(
        &root.join("enrollment.json"),
        br#"{"collector_id":"review-collector","stream_id":"review-stream"}"#,
    )?;
    bootstrap_archive(&mut admin, &root, 60).await?;
    let generation = new_generation(&mut admin, 1, 1).await?;
    replay_generation(&mut admin, &root, generation, 60).await?;
    activate_runtime_generation(&mut admin, generation, None).await?;
    let authority = prepare_api(&mut admin, &root, 60).await?;
    Ok((
        cluster, database, admin, writer, root, profile, roles, authority,
    ))
}

#[tokio::test]
#[ignore = "owned PostgreSQL independent committed-receipt exact retry metadata review"]
async fn committed_prepare_retry_refuses_different_record_locations() -> Result<()> {
    let (_cluster, _database, _admin, mut writer, root, _profile, _roles, authority) =
        setup().await?;
    let archive = OnlineArchive::open(&mut writer, &root, &authority).await?;
    let receipt = archive.append(&mut writer, &[record(1), record(2)]).await?;
    let token = receipt["token"].as_str().unwrap();
    let outcome: Value =
        sqlx::query_scalar("SELECT edda_commander.receipt_outcome($1::text::uuid)")
            .bind(token)
            .fetch_one(&mut writer)
            .await?;
    let exact: Value = sqlx::query_scalar(
        "SELECT edda_commander.prepare_receipt($1::text::uuid,$2::text::uuid,$3,$4)",
    )
    .bind(authority.authority_id.to_string())
    .bind(token)
    .bind(&outcome["artifact"])
    .bind(&outcome["records"])
    .fetch_one(&mut writer)
    .await?;
    ensure!(
        exact["status"] == "committed",
        "exact receipt retry was not idempotent"
    );
    let mut changed = outcome["records"].clone();
    changed[0]["record_index"] = json!(1);
    changed[1]["record_index"] = json!(0);
    let result = sqlx::query_scalar::<_, Value>(
        "SELECT edda_commander.prepare_receipt($1::text::uuid,$2::text::uuid,$3,$4)",
    )
    .bind(authority.authority_id.to_string())
    .bind(token)
    .bind(&outcome["artifact"])
    .bind(changed)
    .fetch_one(&mut writer)
    .await;
    ensure!(
        result.is_err(),
        "committed receipt token accepted changed record_index locations as an exact retry"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "owned PostgreSQL independent online-authority generation freeze review"]
async fn online_authority_cannot_be_staled_by_offline_generation_activation() -> Result<()> {
    let (_cluster, _database, mut admin, mut writer, root, _profile, _roles, authority) =
        setup().await?;
    let candidate = new_generation(&mut admin, 1, 1).await?;
    replay_generation(&mut admin, &root, candidate, 60).await?;
    let archive = OnlineArchive::open(&mut writer, &root, &authority).await?;
    let switched =
        activate_runtime_generation(&mut admin, candidate, Some(authority.generation_id)).await;
    ensure!(
        switched.is_err(),
        "offline generation activation staled a bound live filesystem/SQL authority"
    );
    ensure!(
        receipt_status(&mut writer).await?["generation_id"] == authority.generation_id.to_string()
    );
    archive.append(&mut writer, &[record(1)]).await?;
    let status = receipt_status(&mut writer).await?;
    ensure!(status["receipt_through"] == "1" && status["hashed_through"] == "0");
    ensure!(
        activate_runtime_generation(&mut admin, candidate, Some(authority.generation_id))
            .await
            .is_err(),
        "old hash-prefix checkpoint activated after durable receipt extent advanced"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "owned PostgreSQL independent receipt interval permutation/unsigned-boundary review"]
async fn exact_receipt_extents_match_sparse_set_across_unsigned_boundaries() -> Result<()> {
    let (_cluster, _database, mut admin, mut writer, root, profile, _roles, authority) =
        setup().await?;
    let archive = OnlineArchive::open(&mut writer, &root, &authority).await?;
    let order = [
        20,
        1,
        3,
        4,
        2,
        19,
        18,
        17,
        16,
        15,
        14,
        13,
        12,
        11,
        10,
        9,
        8,
        7,
        6,
        5,
        u64::MAX,
        u64::MAX - 1,
        u64::MAX - 2,
        31,
        33,
        32,
        30,
        29,
        28,
        27,
        26,
        25,
        24,
        23,
        22,
        21,
    ];
    let mut seen = BTreeSet::new();
    for sequence in order {
        archive.append(&mut writer, &[record(sequence)]).await?;
        seen.insert(sequence);
        let mut expected = Vec::<(String, String)>::new();
        let mut first: Option<u64> = None;
        let mut last = 0u64;
        for &n in &seen {
            if first.is_some() && last.checked_add(1) != Some(n) {
                expected.push((first.unwrap().to_string(), last.to_string()));
                first = None;
            }
            first.get_or_insert(n);
            last = n;
        }
        if let Some(first) = first {
            expected.push((first.to_string(), last.to_string()));
        }
        let actual:Vec<(String,String)>=sqlx::query_as("SELECT e.first_sequence::text,e.last_sequence::text FROM edda_commander.receipt_extent e ORDER BY e.first_sequence").fetch_all(&mut admin).await?;
        ensure!(
            actual == expected,
            "receipt extent did not represent the exact sparse received set"
        );
        let mut through = 0u64;
        while through.checked_add(1).is_some_and(|n| seen.contains(&n)) {
            through += 1;
        }
        let status = receipt_status(&mut writer).await?;
        ensure!(
            status["receipt_through"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                == Some(through),
            "sparse receipt falsely advanced a gap"
        );
    }
    let status = receipt_status(&mut writer).await?;
    ensure!(
        status["receipt_through"] == "33"
            && status["highest_sequence"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                == Some(u64::MAX)
    );
    archive.tick(&mut writer).await?;
    let context = read_runtime_context(&mut writer, &profile.checkpoint)
        .await?
        .context("active context absent")?;
    ensure!(
        context.projection.processed_through == 33 && context.transport_gap,
        "bounded reduction hid sparse unsigned tail"
    );
    Ok(())
}

async fn simulate_old_24_profile(db: &mut PgConnection, roles: &CommanderRoles) -> Result<()> {
    let source = include_str!("../../../migrations/0023_commander_metadata.sql");
    let start = source
        .find("CREATE VIEW edda_commander.active_context")
        .context("old context view missing")?;
    let end = source[start..]
        .find("REVOKE ALL ON ALL TABLES")
        .context("old view end missing")?
        + start;
    sqlx::raw_sql(&source[start..end].replace("CREATE VIEW", "CREATE OR REPLACE VIEW"))
        .execute(&mut *db)
        .await?;
    for (name, args) in [
        ("activate_generation", "uuid,uuid"),
        ("index_artifact", "jsonb,jsonb"),
        ("advance_receipt", "integer"),
        (
            "save_checkpoint",
            "uuid,numeric,numeric,text,bytea,jsonb,integer,integer",
        ),
    ] {
        sqlx::raw_sql(&format!("DROP FUNCTION edda_commander.{name}({args});ALTER FUNCTION edda_commander.{name}_unchecked({args}) RENAME TO {name};")).execute(&mut *db).await?;
    }
    sqlx::raw_sql("DROP TABLE edda_commander.pending_receipt,edda_commander.api_authority,edda_commander.receipt_extent;ALTER TABLE edda_commander.progress DROP COLUMN receipt_through;ALTER TABLE edda_commander.artifact DROP COLUMN receipt_token;DELETE FROM edda_commander.schema_migration WHERE version=27;").execute(&mut *db).await?;
    let legacy: BTreeSet<&str> = [
        source,
        include_str!("../../../migrations/0024_commander_service_profile.sql"),
    ]
    .into_iter()
    .flat_map(str::lines)
    .filter_map(|line| {
        line.trim_start()
            .strip_prefix("CREATE FUNCTION edda_commander.")
    })
    .filter_map(|line| line.split_once('(').map(|(name, _)| name))
    .collect();
    let functions=sqlx::query("SELECT p.proname,pg_catalog.pg_get_function_identity_arguments(p.oid) AS args FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname='edda_commander' ORDER BY p.oid").fetch_all(&mut *db).await?;
    for function in functions {
        let name: String = function.get("proname");
        if !legacy.contains(name.as_str()) {
            sqlx::query(&format!(
                "DROP FUNCTION edda_commander.\"{}\"({})",
                name.replace('"', "\"\""),
                function.get::<String, _>("args")
            ))
            .execute(&mut *db)
            .await?;
        }
    }
    sqlx::query(&format!(
        "GRANT EXECUTE ON FUNCTION edda_commander.index_artifact(jsonb,jsonb),edda_commander.advance_receipt(integer),edda_commander.save_checkpoint(uuid,numeric,numeric,text,bytea,jsonb,integer,integer) TO {}",roles.ingest))
    .execute(db)
    .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned PostgreSQL independent old bound profile upgrade and no unrelated grant repair review"]
async fn old_bound_profile_can_upgrade_without_silently_repairing_existing_grants() -> Result<()> {
    let (_cluster, _database, mut admin, mut writer, root, profile, roles, _authority) =
        setup().await?;
    fs::remove_file(root.join(".commander-authority"))?; // generated fixture downgrade only
    simulate_old_24_profile(&mut admin, &roles).await?;
    sqlx::query(&format!(
        "GRANT UPDATE(processed_through) ON edda_commander.checkpoint TO {}",
        roles.ingest
    ))
    .execute(&mut admin)
    .await?;
    ensure!(
        edda_runtime::configure_commander_profile(&mut admin, &profile, &roles)
            .await
            .is_err(),
        "upgrade silently repaired or accepted an old unrelated mutation grant"
    );
    let dangerous: bool = sqlx::query_scalar(
        "SELECT pg_catalog.has_any_column_privilege($1,'edda_commander.checkpoint','UPDATE')",
    )
    .bind(&roles.ingest)
    .fetch_one(&mut admin)
    .await?;
    ensure!(dangerous, "failed upgrade removed an old unrelated grant");
    let applied: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM edda_commander.schema_migration WHERE version=27)",
    )
    .fetch_one(&mut admin)
    .await?;
    ensure!(!applied, "refused upgrade partially committed migration27");
    sqlx::query(&format!(
        "REVOKE UPDATE(processed_through) ON edda_commander.checkpoint FROM {}",
        roles.ingest
    ))
    .execute(&mut admin)
    .await?;
    let upgraded = edda_runtime::configure_commander_profile(&mut admin, &profile, &roles).await?;
    ensure!(
        upgraded["status"] == "commander_profile_configured",
        "healthy legacy binding did not upgrade"
    );
    edda_runtime::verify_commander_service(&mut writer, edda_runtime::CommanderCapability::Ingest)
        .await?;
    ensure!(
        sqlx::query_scalar::<_, Value>("SELECT edda_commander.receipt_status()")
            .fetch_one(&mut writer)
            .await?
            .get("pending")
            .is_some(),
        "upgraded writer lacked new bounded status port"
    );
    ensure!(
        sqlx::query_scalar::<_, Value>("SELECT edda_commander.index_artifact_unchecked('{}','[]')")
            .fetch_one(&mut writer)
            .await
            .is_err(),
        "renamed internal index port retained a runtime grant"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "owned PostgreSQL independent upgrade refuses prior dormant PUBLIC raw-column grants"]
async fn old_profile_public_grants_are_not_silently_repaired_by_upgrade() -> Result<()> {
    let (_cluster, _database, mut admin, _writer, root, profile, roles, _authority) =
        setup().await?;
    fs::remove_file(root.join(".commander-authority"))?;
    simulate_old_24_profile(&mut admin, &roles).await?;
    sqlx::query("GRANT SELECT(record_sha256) ON edda_commander.raw_index TO PUBLIC")
        .execute(&mut admin)
        .await?;
    let result = edda_runtime::configure_commander_profile(&mut admin, &profile, &roles).await;
    ensure!(
        result.is_err(),
        "upgrade silently repaired a preexisting PUBLIC raw-column grant and accepted the profile"
    );
    let retained:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_attribute a CROSS JOIN LATERAL pg_catalog.aclexplode(a.attacl) acl WHERE a.attrelid='edda_commander.raw_index'::regclass AND a.attname='record_sha256' AND acl.grantee=0 AND acl.privilege_type='SELECT')").fetch_one(&mut admin).await?;
    ensure!(
        retained,
        "refused upgrade mutated preexisting PUBLIC column ACL"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "owned PostgreSQL independent metadata-only prepare rollback/privacy review"]
async fn prepared_intent_contains_no_raw_content_and_validation_has_no_receipt_side_effect()
-> Result<()> {
    let (_cluster, _database, mut admin, mut writer, root, _profile, _roles, authority) =
        setup().await?;
    let archive = OnlineArchive::open(&mut writer, &root, &authority).await?;
    let mut secret = record(1);
    secret.record.raw_line = format!(
        "{}\n",
        json!({"event":"ReceiveText","Message":"PRIVATE_INTENT_REVIEW_SENTINEL","StarPos":[987654,345678,456789]})
    );
    secret.record.event_id = secret.record.expected_event_id();
    let stopped = archive
        .append_with_hook(&mut writer, &[secret.clone()], |stage| {
            if stage == ReceiptStage::IntentSynced {
                anyhow::bail!("owned stop after metadata intent");
            }
            Ok(())
        })
        .await;
    ensure!(stopped.is_err());
    let bytes = fs::read(root.join(".commander-receipt-intent"))?;
    ensure!(bytes.len() <= 270336);
    let sql = receipt_status(&mut writer).await?;
    for value in [
        std::str::from_utf8(&bytes)?.to_owned(),
        serde_json::to_string(&sql)?,
    ] {
        for forbidden in [
            "PRIVATE_INTENT_REVIEW_SENTINEL",
            "raw_line",
            "ReceiveText",
            "StarPos",
        ] {
            ensure!(
                !value.contains(forbidden),
                "metadata intent copied raw content"
            );
        }
    }
    let rows:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_commander.raw_index),(SELECT count(*) FROM edda_commander.artifact),(SELECT count(*) FROM edda_commander.receipt_extent)").fetch_one(&mut admin).await?;
    ensure!(
        rows == (0, 0, 0) && sql["receipt_through"] == "0" && sql["pending"].is_object(),
        "validation-only preparation published receipt facts"
    );
    ensure!(fs::read_dir(root.join("batches"))?.next().is_none());
    ensure!(archive.recover(&mut writer).await?["status"] == "aborted_unpublished");
    ensure!(
        receipt_status(&mut writer).await?["pending"].is_null()
            && !root.join(".commander-receipt-intent").exists()
    );
    archive.append(&mut writer, &[secret]).await?;
    ensure!(receipt_status(&mut writer).await?["receipt_through"] == "1");
    Ok(())
}

#[tokio::test]
#[ignore = "owned PostgreSQL independent online receipt profile-capacity rollback review"]
async fn online_receipt_capacity_failure_preserves_prior_raw_and_leaves_no_new_intent() -> Result<()>
{
    let first = record(1);
    let first_bytes =
        serde_json::to_vec(&json!({"archive_version":1,"records":[first.clone()]}))?.len() as u64;
    for limit in ["history", "raw", "artifacts", "archive"] {
        let mut profile = profile()?;
        match limit {
            "history" => profile.max_history_records = 1,
            "raw" => profile.max_raw_bytes = first.record.raw_line.len() as u64,
            "artifacts" => profile.max_artifacts = 1,
            "archive" => profile.max_archive_bytes = first_bytes,
            _ => unreachable!(),
        }
        let (_cluster, _database, mut admin, mut writer, root, _profile, _roles, authority) =
            setup_profile(profile).await?;
        let archive = OnlineArchive::open(&mut writer, &root, &authority).await?;
        archive
            .append(&mut writer, std::slice::from_ref(&first))
            .await?;
        let before = receipt_status(&mut writer).await?;
        ensure!(
            archive.append(&mut writer, &[record(2)]).await.is_err(),
            "profile {limit} capacity was ignored"
        );
        let after = receipt_status(&mut writer).await?;
        ensure!(
            after == before
                && after["pending"].is_null()
                && !root.join(".commander-receipt-intent").exists(),
            "capacity failure changed receipt progress or left new acquisition intent"
        );
        let rows:(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_commander.raw_index),(SELECT count(*) FROM edda_commander.artifact)").fetch_one(&mut admin).await?;
        ensure!(
            rows == (1, 1) && fs::read_dir(root.join("batches"))?.count() == 1,
            "capacity failure published or discarded a raw artifact"
        );
    }
    Ok(())
}
