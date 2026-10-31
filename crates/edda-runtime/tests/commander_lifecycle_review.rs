//! Independent optional checkpoint-lifecycle review; owned SQL/raw only.
#![cfg(unix)]
use anyhow::{Result, ensure};
use edda_commander::*;
use edda_domain::{CoarseInterest, CollectorId, CommanderId, PositionLy};
#[path = "../../edda-cache/tests/support/mod.rs"]
#[allow(dead_code)]
mod cache_fixture;
use edda_journal_protocol::{JournalRecord, event_id};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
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
fn record(n: u64, event: &str) -> StoredRecord {
    let raw_line = format!("{event}\r\n");
    let file_id = "lifecycle-review\0file".to_owned();
    let byte_offset = n * 4096;
    StoredRecord {
        record: JournalRecord {
            sequence: n,
            event_id: event_id(&file_id, byte_offset, &raw_line),
            file_id,
            byte_offset,
            raw_line,
        },
        received_at_unix: 100,
    }
}
#[allow(dead_code)]
struct Fixture {
    db: PgConnection,
    database: IsolatedDatabase,
    cluster: IsolatedPostgres,
    root: PathBuf,
    profile: CommanderProfile,
    roles: CommanderRoles,
    authority: ApiAuthority,
    active: uuid::Uuid,
    retired: Option<uuid::Uuid>,
}
impl Fixture {
    async fn new(retired: bool) -> Result<Self> {
        let cluster = IsolatedPostgres::start().await?;
        let database = cluster.create_database().await?;
        let mut db = database.connect().await?;
        let profile = CommanderProfile {
            profile_id: uuid::Uuid::new_v4(),
            commander_id: CommanderId::new("lifecycle-review")?,
            collector_id: CollectorId::new("lifecycle-review")?,
            stream_id: "lifecycle-review-stream".into(),
            max_history_records: 1000,
            max_raw_bytes: 8388608,
            max_archive_bytes: 16777216,
            max_artifacts: 100,
            checkpoint: CheckpointBounds {
                max_bytes: 4096,
                max_material_items_per_category: 8,
                max_material_name_bytes: 128,
                max_exploration_systems: 8,
                max_exploration_bodies_per_system: 8,
                max_warning_codes: 64,
            },
        };
        let roles = CommanderRoles::with_prefix(database.name());
        edda_runtime::configure_commander_profile(&mut db, &profile, &roles).await?;
        let root = cluster.root().join("lifecycle-raw");
        directory(&root)?;
        directory(&root.join("records"))?;
        directory(&root.join("batches"))?;
        write(&root.join("store.lock"), b"")?;
        write(
            &root.join("enrollment.json"),
            br#"{"collector_id":"lifecycle-review","stream_id":"lifecycle-review-stream"}"#,
        )?;
        let records = vec![
            record(
                1,
                r#"{"event":"Location","SystemAddress":18446744073709551615,"StarPos":[1,2,3]}"#,
            ),
            record(
                2,
                r#"{"event":"Materials","Raw":[{"Name":"polonium","Count":5}],"Manufactured":[],"Encoded":[]}"#,
            ),
            record(3, "malformed PRIVATE_LIFECYCLE_REVIEW_SENTINEL"),
        ];
        write(
            &root
                .join("batches")
                .join(format!("{}.json", uuid::Uuid::new_v4())),
            &serde_json::to_vec(&json!({"archive_version":1,"records":records}))?,
        )?;
        bootstrap_archive(&mut db, &root, 60).await?;
        let first = new_generation(&mut db, 1, 1).await?;
        replay_generation(&mut db, &root, first, 60).await?;
        activate_runtime_generation(&mut db, first, None).await?;
        let active = if retired {
            let next = new_generation(&mut db, 1, 1).await?;
            replay_generation(&mut db, &root, next, 60).await?;
            activate_runtime_generation(&mut db, next, Some(first)).await?;
            next
        } else {
            first
        };
        let authority = prepare_api(&mut db, &root, 60).await?;
        Ok(Self {
            db,
            database,
            cluster,
            root,
            profile,
            roles,
            authority,
            active,
            retired: retired.then_some(first),
        })
    }
    async fn source_generation(&mut self) -> Result<String> {
        Ok(
            sqlx::query_scalar("SELECT source_generation FROM edda_commander.active_interest")
                .fetch_one(&mut self.db)
                .await?,
        )
    }
    async fn body(&mut self) -> Result<Value> {
        let mut body = serde_json::Map::new();
        for table in [
            "schema_migration",
            "profile",
            "role_binding",
            "progress",
            "artifact",
            "raw_index",
            "receipt_extent",
            "generation",
            "checkpoint",
            "api_authority",
            "pending_receipt",
        ] {
            let rows:Vec<Value>=sqlx::query_scalar(&format!("SELECT pg_catalog.to_jsonb(t) FROM edda_commander.{table} t ORDER BY pg_catalog.to_jsonb(t)::pg_catalog.text")).fetch_all(&mut self.db).await?;
            body.insert(table.into(), Value::Array(rows));
        }
        for table in ["generation_policy", "physical_rebind"] {
            let present: bool = sqlx::query_scalar("SELECT pg_catalog.to_regclass($1) IS NOT NULL")
                .bind(format!("edda_commander.{table}"))
                .fetch_one(&mut self.db)
                .await?;
            if present {
                let rows:Vec<Value>=sqlx::query_scalar(&format!("SELECT pg_catalog.to_jsonb(t) FROM edda_commander.{table} t ORDER BY pg_catalog.to_jsonb(t)::text")).fetch_all(&mut self.db).await?;
                body.insert(table.into(), Value::Array(rows));
            }
        }
        Ok(Value::Object(body))
    }
    fn raw(&self) -> Result<Vec<(String, Vec<u8>)>> {
        let mut files = vec![];
        for folder in ["records", "batches"] {
            for entry in fs::read_dir(self.root.join(folder))? {
                let entry = entry?;
                files.push((
                    format!("{folder}/{}", entry.file_name().to_str().unwrap()),
                    fs::read(entry.path())?,
                ));
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(files)
    }
    async fn snapshot(&mut self) -> Result<BackupSnapshot> {
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.root.join("store.lock"))?;
        lock.try_lock()?;
        verify_backup_archive(
            &mut self.db,
            &self.root,
            &lock,
            100,
            1000,
            16777216,
            60,
            None,
        )
        .await
    }
    fn limits() -> RebindLimits {
        RebindLimits {
            max_files: 100,
            max_records: 1000,
            max_archive_bytes: 16777216,
            max_seconds: 60,
        }
    }
    async fn lifecycle(&mut self) -> Result<GenerationLifecycleStatus> {
        edda_runtime::commander_setup_generation_lifecycle(
            &mut self.db,
            &self.root,
            &Self::limits(),
        )
        .await?;
        edda_runtime::commander_generation_lifecycle_status(
            &mut self.db,
            &self.root,
            &Self::limits(),
        )
        .await
    }
}

#[tokio::test]
#[ignore = "owned legacy27 orphan-building history reaches conservative capacity without automatic raw/identity deletion or source generation change"]
async fn legacy_orphan_builds_stop_at_capacity_without_inventing_abort_or_deletion() -> Result<()> {
    let mut f = Fixture::new(false).await?;
    let raw = f.raw()?;
    let source = f.source_generation().await?;
    let mut ids = vec![f.active];
    for _ in 0..3 {
        ids.push(new_generation(&mut f.db, 1, 1).await?);
    }
    let before = f.body().await?;
    ensure!(
        new_generation(&mut f.db, 1, 1).await.is_err(),
        "legacy building generations silently exceeded the existing bound"
    );
    ensure!(f.body().await? == before && f.raw()? == raw && f.source_generation().await? == source);
    let generations: Vec<String> =
        sqlx::query_scalar("SELECT id::text FROM edda_commander.generation")
            .fetch_all(&mut f.db)
            .await?;
    ensure!(generations.len() == 4 && ids.iter().all(|id| generations.contains(&id.to_string())));
    let builders: i64 =
        sqlx::query_scalar("SELECT count(*) FROM edda_commander.generation WHERE state='building'")
            .fetch_one(&mut f.db)
            .await?;
    ensure!(builders == 3);
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned real legacy snapshot and decoder-only30 DTO compatibility, bounded inventory/policy and optional-field semantics"]
async fn snapshot_v1_omission_and_v2_policy_counts_are_strictly_versioned() -> Result<()> {
    let mut f = Fixture::new(true).await?;
    let legacy = f.snapshot().await?;
    ensure!(legacy.version == 1);
    let old = serde_json::to_value(&legacy)?;
    for field in [
        "generation_policy",
        "resident_generation_count",
        "pruned_checkpoint_count",
    ] {
        ensure!(
            old.get(field).is_none(),
            "legacy snapshot serialized a new optional lifecycle field"
        );
    }
    let decoded: BackupSnapshot = serde_json::from_value(old)?;
    decoded.validate()?;
    ensure!(decoded == legacy);
    // Decoder-only shape fixture. This does not install30 or claim a real
    // lifecycle operation; actual SQL policy/retirement tests are separate.
    let mut current = legacy.clone();
    current.version = 2;
    for (version, sql) in [
        (
            28,
            include_str!("../../../migrations/0028_quarantined_commander_rebind.sql"),
        ),
        (
            30,
            include_str!("../../../migrations/0030_commander_checkpoint_lifecycle.sql"),
        ),
    ] {
        current.migrations.push(BackupMigration {
            version,
            sha256: format!("{:x}", Sha256::digest(sql)),
        });
    }
    current.generation_policy = Some(GenerationPolicy {
        version: 1,
        revision: 1,
        configured: true,
        resident_limit: 4,
        metadata_limit: 128,
        sha256: "a".repeat(64),
    });
    current.resident_generation_count = Some(2);
    current.pruned_checkpoint_count = Some(0);
    current.validate()?;
    let mut max = current.clone();
    max.generation_count = 128;
    max.resident_generation_count = Some(4);
    max.pruned_checkpoint_count = Some(124);
    max.validate()?;
    let mut missing = current.clone();
    missing.generation_policy = None;
    ensure!(missing.validate().is_err());
    let mut wrong = current.clone();
    wrong.version = 1;
    ensure!(wrong.validate().is_err());
    let mut wrong = current.clone();
    wrong.migrations.pop();
    ensure!(wrong.validate().is_err());
    let mut wrong = current.clone();
    wrong.migrations.last_mut().unwrap().sha256 = "b".repeat(64);
    ensure!(wrong.validate().is_err());
    let mut wrong = legacy;
    wrong.version = 2;
    ensure!(wrong.validate().is_err());
    for (resident, pruned, total) in [
        (0, 2, 2),
        (5, 0, 5),
        (1, u32::MAX, u32::MAX),
        (4, 127, 131),
        (1, 128, 129),
        (1, 2, 2),
    ] {
        let mut wrong = current.clone();
        wrong.resident_generation_count = Some(resident);
        wrong.pruned_checkpoint_count = Some(pruned);
        wrong.generation_count = total;
        ensure!(
            wrong.validate().is_err(),
            "lifecycle snapshot accepted invalid/overflowing resident-pruned inventory"
        );
    }
    for (resident, metadata, revision, configured) in [
        (0, 128, 1, true),
        (5, 128, 1, true),
        (4, 129, 1, true),
        (4, 128, u64::MAX, true),
        (4, 128, 0, true),
        (4, 128, 0, false),
    ] {
        let mut wrong = current.clone();
        let policy = wrong.generation_policy.as_mut().unwrap();
        policy.resident_limit = resident;
        policy.metadata_limit = metadata;
        policy.revision = revision;
        policy.configured = configured;
        ensure!(
            wrong.validate().is_err(),
            "lifecycle snapshot accepted an invalid policy DTO"
        );
    }
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned actual SQL trace proves over-profile checkpoint is rejected before checkpoint-row serialization or payload fetch"]
async fn oversized_checkpoint_is_rejected_by_inventory_before_sql_payload_allocation() -> Result<()>
{
    let mut f = Fixture::new(false).await?;
    let raw = f.raw()?;
    let invalid = vec![b'x'; 8192];
    sqlx::query("UPDATE edda_commander.checkpoint SET state_bytes=$2,state_sha256=pg_catalog.encode(pg_catalog.sha256($2),'hex') WHERE generation_id=$1::pg_catalog.text::pg_catalog.uuid").bind(f.active.to_string()).bind(invalid).execute(&mut f.db).await?;
    let before = f.body().await?;
    // Log only this owned synthetic operator's reads. The mutation/bind carrying
    // checkpoint bytes happened before logging; no private content is emitted.
    sqlx::query("SET log_statement='all'")
        .execute(&mut f.db)
        .await?;
    let log = f.cluster.root().join("postgres.log");
    let start = usize::try_from(fs::metadata(&log)?.len())?;
    let result = f.snapshot().await;
    sqlx::query("SET log_statement='none'")
        .execute(&mut f.db)
        .await?;
    ensure!(
        result.is_err(),
        "over-profile checkpoint passed backup lifecycle inventory"
    );
    let mut bytes = vec![];
    fs::File::open(log)?.take(4194305).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4194304 && start <= bytes.len());
    let trace = std::str::from_utf8(&bytes[start..])?;
    ensure!(
        trace.contains("AS invalid FROM edda_commander.generation"),
        "owned SQL trace did not reach the byte/cardinality inventory gate"
    );
    ensure!(
        !trace.contains("AS checkpoint_hash FROM edda_commander.generation")
            && !trace.contains("THEN state_bytes END FROM edda_commander.checkpoint"),
        "invalid inventory reached checkpoint serialization/payload SELECT"
    );
    ensure!(f.body().await? == before && f.raw()? == raw);
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned actual30 policy/plan CAS, exact retired payload-only pruning, idempotency and stable source generation"]
async fn actual_retired_reclamation_preserves_identity_receipts_metadata_and_source_generation()
-> Result<()> {
    let mut f = Fixture::new(true).await?;
    let raw = f.raw()?;
    let source = f.source_generation().await?;
    let marker = fs::read(f.root.join(".commander-authority"))?;
    edda_cache::migrate(&mut f.db).await?;
    let mut policy = cache_fixture::policy();
    policy.commander_id = f.profile.commander_id.clone();
    edda_cache::configure(&mut f.db, &policy, None).await?;
    let interest = CoarseInterest {
        schema_version: 1,
        commander_id: f.profile.commander_id.clone(),
        source_generation: source.clone(),
        source_revision: 3,
        confirmed_position: Some(PositionLy {
            x: 1.0,
            y: 2.0,
            z: 3.0,
        }),
        observed_at: None,
        received_at_unix: Some(100),
        transport_gap: false,
    };
    edda_cache::update_interest(&mut f.db, &interest).await?;
    let cache_before: Value =
        sqlx::query_scalar("SELECT pg_catalog.to_jsonb(i) FROM edda_cache.interest i")
            .fetch_one(&mut f.db)
            .await?;
    let public_generation: i64 =
        sqlx::query_scalar("SELECT generation FROM edda_catalog.catalog_state WHERE singleton")
            .fetch_one(&mut f.db)
            .await?;
    let status = f.lifecycle().await?;
    ensure!(
        !status.fence.policy.configured
            && status.usage.total_metadata == 2
            && status.usage.resident_generations == 2
    );
    let request = GenerationPolicyRequest {
        version: 1,
        fence: status.fence,
        resident_limit: 4,
        metadata_limit: 8,
    };
    let configured = edda_runtime::commander_configure_generation_policy(
        &mut f.db,
        &f.root,
        &Fixture::limits(),
        &request,
    )
    .await?;
    ensure!(configured.configured && configured.revision == 1);
    let target = f.retired.unwrap();
    let plan = edda_runtime::commander_plan_generation_reclaim(
        &mut f.db,
        &f.root,
        &Fixture::limits(),
        &[target],
    )
    .await?;
    let before = f.body().await?;
    let mut tampered = plan.clone();
    tampered.sha256 = "a".repeat(64);
    ensure!(
        edda_runtime::commander_reclaim_generation_checkpoints(
            &mut f.db,
            &f.root,
            &Fixture::limits(),
            &tampered
        )
        .await
        .is_err()
    );
    ensure!(f.body().await? == before);
    let status =
        edda_runtime::commander_generation_lifecycle_status(&mut f.db, &f.root, &Fixture::limits())
            .await?;
    let request = GenerationPolicyRequest {
        version: 1,
        fence: status.fence,
        resident_limit: 4,
        metadata_limit: 9,
    };
    edda_runtime::commander_configure_generation_policy(
        &mut f.db,
        &f.root,
        &Fixture::limits(),
        &request,
    )
    .await?;
    let before = f.body().await?;
    ensure!(
        edda_runtime::commander_reclaim_generation_checkpoints(
            &mut f.db,
            &f.root,
            &Fixture::limits(),
            &plan
        )
        .await
        .is_err(),
        "stale policy plan reclaimed a payload"
    );
    ensure!(f.body().await? == before);
    let plan = edda_runtime::commander_plan_generation_reclaim(
        &mut f.db,
        &f.root,
        &Fixture::limits(),
        &[target],
    )
    .await?;
    let metadata:Value=sqlx::query_scalar("SELECT pg_catalog.to_jsonb(c)-'state_bytes'-'payload_state' FROM edda_commander.checkpoint c WHERE generation_id=$1::text::uuid").bind(target.to_string()).fetch_one(&mut f.db).await?;
    let receipt = edda_runtime::commander_reclaim_generation_checkpoints(
        &mut f.db,
        &f.root,
        &Fixture::limits(),
        &plan,
    )
    .await?;
    ensure!(
        receipt["status"] == "reclaimed"
            && receipt["newly_pruned"] == 1
            && receipt["generation_identities_deleted"] == false
            && receipt["raw_records_deleted"] == false
    );
    let after:Value=sqlx::query_scalar("SELECT pg_catalog.to_jsonb(c)-'state_bytes'-'payload_state' FROM edda_commander.checkpoint c WHERE generation_id=$1::text::uuid").bind(target.to_string()).fetch_one(&mut f.db).await?;
    ensure!(
        after == metadata,
        "pruning changed retained checkpoint metadata"
    );
    let pruned:bool=sqlx::query_scalar("SELECT state_bytes IS NULL AND payload_state='pruned' FROM edda_commander.checkpoint WHERE generation_id=$1::text::uuid").bind(target.to_string()).fetch_one(&mut f.db).await?;
    ensure!(pruned);
    ensure!(
        read_generation(&mut f.db, target).await.is_err(),
        "pruned checkpoint was presented as a usable projection"
    );
    ensure!(
        replay_generation(&mut f.db, &f.root, target, 60)
            .await
            .is_err(),
        "pruned identity silently became a fresh build"
    );
    let before = f.body().await?;
    let repeat = edda_runtime::commander_reclaim_generation_checkpoints(
        &mut f.db,
        &f.root,
        &Fixture::limits(),
        &plan,
    )
    .await?;
    ensure!(
        repeat["status"] == "coalesced" && repeat["newly_pruned"] == 0 && f.body().await? == before
    );
    ensure!(
        f.raw()? == raw
            && f.source_generation().await? == source
            && fs::read(f.root.join(".commander-authority"))? == marker
    );
    ensure!(
        edda_cache::update_interest(&mut f.db, &interest).await?["changed"] == false,
        "reclaim caused an ordinary cache refresh to invent a source change"
    );
    let cache_after: Value =
        sqlx::query_scalar("SELECT pg_catalog.to_jsonb(i) FROM edda_cache.interest i")
            .fetch_one(&mut f.db)
            .await?;
    ensure!(
        cache_after == cache_before
            && sqlx::query_scalar::<_, i64>(
                "SELECT generation FROM edda_catalog.catalog_state WHERE singleton"
            )
            .fetch_one(&mut f.db)
            .await?
                == public_generation
    );
    ensure!(
        read_runtime_context(&mut f.db, &f.profile.checkpoint)
            .await?
            .unwrap()
            .projection
            .processed_through
            == 3
    );
    let snapshot = f.snapshot().await?;
    ensure!(
        snapshot.version == 2
            && snapshot.generation_count == 2
            && snapshot.resident_generation_count == Some(1)
            && snapshot.pruned_checkpoint_count == Some(1)
    );
    let new = new_generation(&mut f.db, 1, 1).await?;
    ensure!(new != target && new != f.active);
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned actual30 active/building/duplicate/missing candidate refusal, policy CAS and raw-BEGIN no implicit caller commit"]
async fn lifecycle_refuses_protected_candidates_bad_fences_and_raw_transactions_without_mutation()
-> Result<()> {
    let mut f = Fixture::new(true).await?;
    let status = f.lifecycle().await?;
    let builder = new_generation(&mut f.db, 1, 1).await?;
    let before = f.body().await?;
    for ids in [
        vec![f.active],
        vec![builder],
        vec![f.retired.unwrap(), f.retired.unwrap()],
        vec![uuid::Uuid::new_v4()],
        vec![],
        vec![uuid::Uuid::new_v4(); 4],
    ] {
        ensure!(
            edda_runtime::commander_plan_generation_reclaim(
                &mut f.db,
                &f.root,
                &Fixture::limits(),
                &ids
            )
            .await
            .is_err()
        );
        ensure!(f.body().await? == before);
    }
    let base = GenerationPolicyRequest {
        version: 1,
        fence: status.fence,
        resident_limit: 4,
        metadata_limit: 8,
    };
    let mut wrong = base.clone();
    wrong.fence.authority.authority_id = uuid::Uuid::new_v4();
    ensure!(
        edda_runtime::commander_configure_generation_policy(
            &mut f.db,
            &f.root,
            &Fixture::limits(),
            &wrong
        )
        .await
        .is_err()
    );
    let mut wrong = base.clone();
    wrong.fence.active_state_sha256 = "b".repeat(64);
    ensure!(
        edda_runtime::commander_configure_generation_policy(
            &mut f.db,
            &f.root,
            &Fixture::limits(),
            &wrong
        )
        .await
        .is_err()
    );
    let mut wrong = base.clone();
    wrong.fence.policy.revision += 1;
    ensure!(
        edda_runtime::commander_configure_generation_policy(
            &mut f.db,
            &f.root,
            &Fixture::limits(),
            &wrong
        )
        .await
        .is_err()
    );
    for (resident, metadata) in [(0, 8), (5, 8), (4, 129), (1, 8), (4, 1)] {
        let mut wrong = base.clone();
        wrong.resident_limit = resident;
        wrong.metadata_limit = metadata;
        ensure!(
            edda_runtime::commander_configure_generation_policy(
                &mut f.db,
                &f.root,
                &Fixture::limits(),
                &wrong
            )
            .await
            .is_err()
        );
    }
    ensure!(f.body().await? == before);
    sqlx::query("CREATE TABLE public.lifecycle_review_pending(value integer)")
        .execute(&mut f.db)
        .await?;
    sqlx::raw_sql("BEGIN;INSERT INTO public.lifecycle_review_pending VALUES(123)")
        .execute(&mut f.db)
        .await?;
    ensure!(generation_policy(&mut f.db).await.is_err());
    ensure!(generation_usage(&mut f.db).await.is_err());
    ensure!(
        edda_runtime::commander_configure_generation_policy(
            &mut f.db,
            &f.root,
            &Fixture::limits(),
            &base
        )
        .await
        .is_err()
    );
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM public.lifecycle_review_pending")
        .fetch_one(&mut f.db)
        .await?;
    ensure!(
        pending == 1,
        "refused lifecycle operation rolled back its caller's raw transaction"
    );
    sqlx::query("ROLLBACK").execute(&mut f.db).await?;
    ensure!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM public.lifecycle_review_pending")
            .fetch_one(&mut f.db)
            .await?
            == 0,
        "lifecycle helper committed caller state"
    );
    ensure!(f.body().await? == before);
    let mut tx = f.db.begin().await?;
    generation_policy(&mut tx).await?;
    generation_usage(&mut tx).await?;
    tx.rollback().await?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned actual30 private role denials and strict current/session operator qualification before policy mutation"]
async fn lifecycle_ports_refuse_runtime_roles_downscoped_operators_and_untrusted_sessions()
-> Result<()> {
    let mut f = Fixture::new(true).await?;
    let status = f.lifecycle().await?;
    let request = GenerationPolicyRequest {
        version: 1,
        fence: status.fence,
        resident_limit: 4,
        metadata_limit: 8,
    };
    let value = serde_json::to_value(&request)?;
    let before = f.body().await?;
    let raw = f.raw()?;
    for (role, capability) in [
        (&f.roles.ingest, edda_runtime::CommanderCapability::Ingest),
        (&f.roles.reader, edda_runtime::CommanderCapability::Reader),
        (
            &f.roles.interest,
            edda_runtime::CommanderCapability::Interest,
        ),
    ] {
        let login = format!(
            "{}_life_{}",
            f.database.name(),
            match capability {
                edda_runtime::CommanderCapability::Ingest => "writer",
                edda_runtime::CommanderCapability::Reader => "reader",
                edda_runtime::CommanderCapability::Interest => "interest",
            }
        );
        sqlx::raw_sql(&format!("CREATE ROLE {login} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;GRANT {role} TO {login}")).execute(&mut f.db).await?;
        let mut service =
            PgConnection::connect_with(&f.database.options().username(&login)).await?;
        edda_runtime::verify_commander_service(&mut service, capability).await?;
        for sql in [
            "SELECT edda_commander.generation_configure($1)",
            "SELECT edda_commander.generation_plan($1)",
            "SELECT edda_commander.generation_reclaim($1)",
        ] {
            ensure!(
                sqlx::query(sql)
                    .bind(&value)
                    .execute(&mut service)
                    .await
                    .is_err(),
                "private service obtained an operator lifecycle port"
            );
        }
        ensure!(
            edda_runtime::commander_generation_lifecycle_status(
                &mut service,
                &f.root,
                &Fixture::limits()
            )
            .await
            .is_err()
        );
    }
    ensure!(f.body().await? == before);
    sqlx::query("SELECT pg_catalog.pg_advisory_lock(734781944::bigint)")
        .execute(&mut f.db)
        .await?;
    sqlx::query(&format!("SET ROLE {}", f.roles.owner))
        .execute(&mut f.db)
        .await?;
    let refused = sqlx::query("SELECT edda_commander.generation_configure($1)")
        .bind(&value)
        .execute(&mut f.db)
        .await;
    sqlx::query("RESET ROLE").execute(&mut f.db).await?;
    sqlx::query("SELECT pg_catalog.pg_advisory_unlock(734781944::bigint)")
        .execute(&mut f.db)
        .await?;
    ensure!(
        refused.is_err(),
        "trusted operator session bypassed nonoperator current role"
    );
    ensure!(f.body().await? == before);
    let login = format!("{}_life_untrusted", f.database.name());
    // The deliberate owning test definer supplies trusted current_user while
    // the real connected session remains untrusted. It does not publish grants.
    sqlx::raw_sql(&format!("CREATE ROLE {login} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;CREATE SCHEMA lifecycle_review;CREATE FUNCTION lifecycle_review.check_operator(enforce boolean,p jsonb) RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$BEGIN IF enforce THEN PERFORM edda_commander.generation_configure(p);END IF;RETURN current_user<>session_user;END;$$;REVOKE ALL ON FUNCTION lifecycle_review.check_operator(boolean,jsonb) FROM PUBLIC;GRANT USAGE ON SCHEMA lifecycle_review TO {login};GRANT EXECUTE ON FUNCTION lifecycle_review.check_operator(boolean,jsonb) TO {login}")).execute(&mut f.db).await?;
    let mut service = PgConnection::connect_with(&f.database.options().username(&login)).await?;
    let distinct: bool = sqlx::query_scalar("SELECT lifecycle_review.check_operator(false,$1)")
        .bind(&value)
        .fetch_one(&mut service)
        .await?;
    ensure!(distinct);
    sqlx::query("SELECT pg_catalog.pg_advisory_lock(734781944::bigint)")
        .execute(&mut service)
        .await?;
    let refused = sqlx::query("SELECT lifecycle_review.check_operator(true,$1)")
        .bind(&value)
        .execute(&mut service)
        .await;
    sqlx::query("SELECT pg_catalog.pg_advisory_unlock(734781944::bigint)")
        .execute(&mut service)
        .await?;
    ensure!(
        refused.is_err(),
        "trusted definer bypassed untrusted service session"
    );
    ensure!(f.body().await? == before && f.raw()? == raw);
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "owned actual28/30 prepared rebind freezes policy, refuses lifecycle mutation and protects last previous/next checkpoint references"]
async fn pending_rebind_policy_cas_and_last_reference_protection_preserve_raw_authority()
-> Result<()> {
    let mut f = Fixture::new(true).await?;
    let status = f.lifecycle().await?;
    let request = GenerationPolicyRequest {
        version: 1,
        fence: status.fence,
        resident_limit: 4,
        metadata_limit: 16,
    };
    edda_runtime::commander_configure_generation_policy(
        &mut f.db,
        &f.root,
        &Fixture::limits(),
        &request,
    )
    .await?;
    let status =
        edda_runtime::commander_generation_lifecycle_status(&mut f.db, &f.root, &Fixture::limits())
            .await?;
    let policy_revision = status.fence.policy.revision;
    let request = GenerationPolicyRequest {
        version: 1,
        fence: status.fence,
        resident_limit: 4,
        metadata_limit: 17,
    };
    let old = f.retired.unwrap();
    let plan = edda_runtime::commander_plan_generation_reclaim(
        &mut f.db,
        &f.root,
        &Fixture::limits(),
        &[old],
    )
    .await?;
    let previous = f.active;
    let raw = f.raw()?;
    let copy = f.cluster.root().join("lifecycle-restored-copy");
    directory(&copy)?;
    directory(&copy.join("records"))?;
    directory(&copy.join("batches"))?;
    for name in [
        "enrollment.json",
        ".commander-authority",
        "processing.jsonl",
    ] {
        let path = f.root.join(name);
        if path.exists() {
            write(&copy.join(name), &fs::read(path)?)?;
        }
    }
    for (path, bytes) in &raw {
        write(&copy.join(path), bytes)?;
    }
    write(&copy.join("store.lock"), b"")?;
    let marker = format!("edda-restore-v1:{}\n", uuid::Uuid::new_v4());
    let marker = marker.as_bytes();
    write(&copy.join(".restore-incomplete"), marker)?;
    let stopped = edda_runtime::commander_operator::rebind_commander_physical_with_hook(
        &mut f.db,
        &copy,
        &f.authority,
        marker,
        &Fixture::limits(),
        |stage| {
            if stage == RebindStage::Prepared {
                anyhow::bail!("controlled prepared-stage stop");
            }
            Ok(())
        },
    )
    .await;
    let error = stopped.expect_err("controlled prepared-stage stop did not stop");
    ensure!(
        format!("{error:#}").contains("controlled prepared-stage stop"),
        "rebind failed before controlled prepared stage: {error:#}"
    );
    let phase: String =
        sqlx::query_scalar("SELECT state FROM edda_commander.physical_rebind WHERE singleton")
            .fetch_one(&mut f.db)
            .await?;
    ensure!(phase == "prepared");
    let intent = fs::read(copy.join(".commander-rebind-intent"))?;
    let mut legacy_intent: Value = serde_json::from_slice(&intent)?;
    legacy_intent
        .as_object_mut()
        .unwrap()
        .remove("policy_fence");
    legacy_intent["generation_count"] = json!(4);
    let accepted: bool = sqlx::query_scalar("SELECT edda_commander.valid_rebind_intent($1)")
        .bind(legacy_intent)
        .fetch_one(&mut f.db)
        .await?;
    ensure!(
        !accepted,
        "legacy rebind intent without policy fence accepted more than three prior identities"
    );
    let before = f.body().await?;
    sqlx::query("SELECT pg_catalog.pg_advisory_lock(734781944::bigint)")
        .execute(&mut f.db)
        .await?;
    let configure = sqlx::query("SELECT edda_commander.generation_configure($1)")
        .bind(serde_json::to_value(&request)?)
        .execute(&mut f.db)
        .await;
    let reclaim = sqlx::query("SELECT edda_commander.generation_reclaim($1)")
        .bind(serde_json::to_value(&plan)?)
        .execute(&mut f.db)
        .await;
    sqlx::query("SELECT pg_catalog.pg_advisory_unlock(734781944::bigint)")
        .execute(&mut f.db)
        .await?;
    ensure!(
        configure.is_err() && reclaim.is_err(),
        "unfinished rebind allowed generation-policy mutation or reclamation"
    );
    ensure!(f.body().await? == before);
    // Simulate out-of-contract operator drift to prove the frozen28/30 policy
    // CAS also detects it; ordinary configure above was correctly refused.
    sqlx::query("UPDATE edda_commander.generation_policy SET revision=revision+1 WHERE singleton")
        .execute(&mut f.db)
        .await?;
    let drifted = f.body().await?;
    ensure!(
        edda_runtime::commander_operator::rebind_commander_physical(
            &mut f.db,
            &copy,
            &f.authority,
            marker,
            &Fixture::limits()
        )
        .await
        .is_err(),
        "prepared rebind accepted policy drift"
    );
    ensure!(
        f.body().await? == drifted
            && fs::read(copy.join(".commander-rebind-intent"))? == intent
            && fs::read(copy.join(".restore-incomplete"))? == marker
    );
    for (path, bytes) in &raw {
        ensure!(fs::read(copy.join(path))? == *bytes);
    }
    sqlx::query("UPDATE edda_commander.generation_policy SET revision=$1 WHERE singleton")
        .bind(i64::try_from(policy_revision)?)
        .execute(&mut f.db)
        .await?;
    let outcome = edda_runtime::commander_operator::rebind_commander_physical(
        &mut f.db,
        &copy,
        &f.authority,
        marker,
        &Fixture::limits(),
    )
    .await?;
    ensure!(!outcome.services_activated && outcome.quarantine_cleared);
    f.root = copy;
    f.authority = outcome.authority;
    f.active = f.authority.generation_id;
    let before = f.body().await?;
    for id in [previous, f.active] {
        ensure!(
            edda_runtime::commander_plan_generation_reclaim(
                &mut f.db,
                &f.root,
                &Fixture::limits(),
                &[id]
            )
            .await
            .is_err(),
            "last physical-rebind previous/next checkpoint reference was reclaimable"
        );
    }
    ensure!(f.body().await? == before);
    let source = f.source_generation().await?;
    let plan = edda_runtime::commander_plan_generation_reclaim(
        &mut f.db,
        &f.root,
        &Fixture::limits(),
        &[old],
    )
    .await?;
    edda_runtime::commander_reclaim_generation_checkpoints(
        &mut f.db,
        &f.root,
        &Fixture::limits(),
        &plan,
    )
    .await?;
    ensure!(f.raw()? == raw && f.source_generation().await? == source);
    let snapshot = f.snapshot().await?;
    ensure!(
        snapshot.generation_count == 3
            && snapshot.resident_generation_count == Some(2)
            && snapshot.pruned_checkpoint_count == Some(1)
    );
    f.cluster.assert_storage_bound()?;
    Ok(())
}
