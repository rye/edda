#![cfg(unix)]
#[path = "../../edda-cache/tests/support/mod.rs"]
#[allow(dead_code)]
mod cache_fixture;
#[path = "../../edda-private-journal/tests/support/mod.rs"]
mod private;
use anyhow::{Context, Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_runtime::backup::{
    BackupLimits, BackupOptions, LocalTools, RestoreOptions, backup, restore,
};
use edda_runtime::{
    CommanderCapability, RoleSet, authorize_commander_login, commander_abort_building_generations,
    commander_configure_generation_policy, commander_generation_lifecycle_status,
    commander_plan_generation_abort, commander_setup_generation_abort,
    commander_setup_generation_lifecycle,
};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
use uuid::Uuid;
struct Fixture {
    cluster: IsolatedPostgres,
    database: IsolatedDatabase,
    db: PgConnection,
    root: PathBuf,
    profile: CommanderProfile,
    roles: CommanderRoles,
    authority: ApiAuthority,
    limits: RebindLimits,
    retired: Uuid,
}
impl Fixture {
    async fn new() -> Result<Self> {
        Self::with_abort(true).await
    }
    async fn with_abort(install_abort: bool) -> Result<Self> {
        Self::with_options(install_abort, true).await
    }
    async fn with_options(install_abort: bool, configure: bool) -> Result<Self> {
        let cluster = IsolatedPostgres::start().await?;
        let database = cluster.create_database().await?;
        let mut db = database.connect().await?;
        edda_runtime::migrate(&mut db).await?;
        edda_runtime::configure_roles(&mut db, &RoleSet::with_prefix(database.name())).await?;
        edda_cache::configure(&mut db, &cache_fixture::policy(), None).await?;
        let roles = CommanderRoles::with_prefix(database.name());
        let profile = CommanderProfile {
            profile_id: Uuid::new_v4(),
            commander_id: CommanderId::new("synthetic")?,
            collector_id: CollectorId::new("abort")?,
            stream_id: "abort-stream".into(),
            max_history_records: 100,
            max_raw_bytes: 1048576,
            max_archive_bytes: 2097152,
            max_artifacts: 100,
            checkpoint: CheckpointBounds {
                max_bytes: 1048576,
                max_material_items_per_category: 32,
                max_material_name_bytes: 128,
                max_exploration_systems: 32,
                max_exploration_bodies_per_system: 32,
                max_warning_codes: 32,
            },
        };
        edda_runtime::configure_commander_profile(&mut db, &profile, &roles).await?;
        let archive = private::Archive::new(cluster.root(), "raw", "abort", "abort-stream")?;
        for path in [
            &archive.path,
            &archive.path.join("records"),
            &archive.path.join("batches"),
        ] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
        private::private_write(&archive.path.join("store.lock"), b"")?;
        for seq in 1..=2 {
            archive.legacy(&private::record(seq,if seq==1 {json!({"event":"Location","SystemAddress":42,"StarPos":[1,2,3]})}else{json!({"event":"Materials","Raw":[{"Name":"polonium","Count":13}],"Manufactured":[],"Encoded":[]})}))?;
        }
        bootstrap_archive(&mut db, &archive.path, 60).await?;
        let retired = new_generation(&mut db, 1, 1).await?;
        replay_generation(&mut db, &archive.path, retired, 60).await?;
        activate_runtime_generation(&mut db, retired, None).await?;
        let active = new_generation(&mut db, 1, 1).await?;
        replay_generation(&mut db, &archive.path, active, 60).await?;
        activate_runtime_generation(&mut db, active, Some(retired)).await?;
        let authority = prepare_api(&mut db, &archive.path, 60).await?;
        let limits = RebindLimits {
            max_files: 100,
            max_records: 100,
            max_archive_bytes: 2097152,
            max_seconds: 60,
        };
        commander_setup_generation_lifecycle(&mut db, &archive.path, &limits).await?;
        let old = generation_usage(&mut db).await?;
        ensure!(
            serde_json::to_value(old)?
                .get("aborted_generations")
                .is_none()
        );
        let status = commander_generation_lifecycle_status(&mut db, &archive.path, &limits).await?;
        if configure {
            commander_configure_generation_policy(
                &mut db,
                &archive.path,
                &limits,
                &GenerationPolicyRequest {
                    version: 1,
                    fence: status.fence,
                    resident_limit: 4,
                    metadata_limit: 8,
                },
            )
            .await?;
        }
        if install_abort {
            commander_setup_generation_abort(&mut db, &archive.path, &limits).await?;
        }
        Ok(Self {
            cluster,
            database,
            db,
            root: archive.path,
            profile,
            roles,
            authority,
            limits,
            retired,
        })
    }
    async fn builds(&mut self) -> Result<(Uuid, Uuid)> {
        let empty = new_generation(&mut self.db, 1, 1).await?;
        let partial = new_generation(&mut self.db, 1, 1).await?;
        let projection = Projection {
            parser_version: 1,
            processed_through: 1,
            ..Default::default()
        };
        let prefix: String = sqlx::query_scalar(
            "SELECT prefix_sha256 FROM edda_commander.raw_index WHERE source_sequence=1",
        )
        .fetch_one(&mut self.db)
        .await?;
        save_projection(
            &mut self.db,
            partial,
            0,
            &prefix,
            &projection,
            &self.profile.checkpoint,
        )
        .await?;
        Ok((empty, partial))
    }
    async fn facts(&mut self) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('raw',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(r) ORDER BY source_sequence) FROM edda_commander.raw_index r),'artifacts',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(a) ORDER BY kind,key) FROM edda_commander.artifact a),'extents',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(e) ORDER BY first_sequence) FROM edda_commander.receipt_extent e),'progress',(SELECT pg_catalog.to_jsonb(p) FROM edda_commander.progress p),'active',(SELECT pg_catalog.to_jsonb(v) FROM edda_commander.active_interest v))").fetch_one(&mut self.db).await?)
    }
    fn local(&self) -> LocalTools {
        LocalTools {
            bin_dir: self.cluster.bin_dir().into(),
            socket_dir: self.cluster.socket_dir(),
            same_host_untunneled_unix_socket: true,
        }
    }
}

#[tokio::test]
#[ignore = "explicit legacy four-identity cap survives abort until a separate reviewed metadata policy change"]
async fn abort_never_expands_the_default_metadata_budget() -> Result<()> {
    let mut f = Fixture::with_options(true, false).await?;
    let (empty, partial) = f.builds().await?;
    let plan =
        commander_plan_generation_abort(&mut f.db, &f.root, &f.limits, &[empty, partial]).await?;
    commander_abort_building_generations(&mut f.db, &f.root, &f.limits, &plan).await?;
    let usage = generation_usage(&mut f.db).await?;
    ensure!(
        usage.total_metadata == 4
            && usage.resident_generations == 2
            && usage.aborted_generations == Some(2)
    );
    ensure!(
        new_generation(&mut f.db, 1, 1).await.is_err(),
        "abort silently expanded permanent metadata capacity"
    );
    let status = commander_generation_lifecycle_status(&mut f.db, &f.root, &f.limits).await?;
    ensure!(!status.fence.policy.configured && status.fence.policy.metadata_limit == 4);
    commander_configure_generation_policy(
        &mut f.db,
        &f.root,
        &f.limits,
        &GenerationPolicyRequest {
            version: 1,
            fence: status.fence,
            resident_limit: 4,
            metadata_limit: 8,
        },
    )
    .await?;
    let fresh = new_generation(&mut f.db, 1, 1).await?;
    ensure!(fresh != empty && fresh != partial);
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit optional31 omission, setup transaction/corruption and pending-receipt/session-identity refusal"]
async fn optional_setup_and_abort_refuse_unverified_builds_and_pending_or_untrusted_work()
-> Result<()> {
    let mut f = Fixture::with_abort(false).await?;
    let held = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(f.root.join("store.lock"))?;
    held.try_lock()?;
    let snap =
        verify_backup_archive(&mut f.db, &f.root, &held, 100, 100, 2097152, 60, None).await?;
    drop(held);
    ensure!(
        snap.version == 2
            && serde_json::to_value(&snap)?
                .get("aborted_generation_count")
                .is_none()
    );
    ensure!(
        serde_json::to_value(generation_usage(&mut f.db).await?)?
            .get("aborted_generations")
            .is_none()
    );
    sqlx::query("CREATE TEMP TABLE setup_sentinel(value integer) ON COMMIT PRESERVE ROWS")
        .execute(&mut f.db)
        .await?;
    sqlx::query("BEGIN").execute(&mut f.db).await?;
    sqlx::query("INSERT INTO setup_sentinel VALUES(1)")
        .execute(&mut f.db)
        .await?;
    ensure!(
        commander_setup_generation_abort(&mut f.db, &f.root, &f.limits)
            .await
            .is_err()
    );
    sqlx::query("ROLLBACK").execute(&mut f.db).await?;
    ensure!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM setup_sentinel")
            .fetch_one(&mut f.db)
            .await?
            == 0
    );
    ensure!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM edda_commander.schema_migration WHERE version=31)"
        )
        .fetch_one(&mut f.db)
        .await?
    );
    let (empty, partial) = f.builds().await?;
    ensure!(
        sqlx::query("UPDATE edda_commander.generation SET state='retired' WHERE id=$1::text::uuid")
            .bind(empty.to_string())
            .execute(&mut f.db)
            .await
            .is_err()
    );
    ensure!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM edda_commander.checkpoint WHERE generation_id=$1::text::uuid"
        )
        .bind(empty.to_string())
        .fetch_one(&mut f.db)
        .await?
            == 0
    );
    sqlx::query("UPDATE edda_commander.checkpoint SET state_sha256=repeat('f',64) WHERE generation_id=$1::text::uuid").bind(partial.to_string()).execute(&mut f.db).await?;
    ensure!(
        commander_setup_generation_abort(&mut f.db, &f.root, &f.limits)
            .await
            .is_err()
    );
    ensure!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM edda_commander.schema_migration WHERE version=31)"
        )
        .fetch_one(&mut f.db)
        .await?
    );
    sqlx::query("UPDATE edda_commander.checkpoint SET state_sha256=pg_catalog.encode(pg_catalog.sha256(state_bytes),'hex') WHERE generation_id=$1::text::uuid").bind(partial.to_string()).execute(&mut f.db).await?;
    ensure!(
        commander_setup_generation_abort(&mut f.db, &f.root, &f.limits)
            .await?
            .aborted_generations
            == Some(0)
    );
    ensure!(
        commander_setup_generation_abort(&mut f.db, &f.root, &f.limits)
            .await?
            .aborted_generations
            == Some(0)
    );
    let online = OnlineArchive::open(&mut f.db, &f.root, &f.authority).await?;
    let row = private::record(
        3,
        json!({"event":"MaterialCollected","Category":"Raw","Name":"polonium","Count":2}),
    );
    ensure!(
        online
            .append_with_hook(&mut f.db, &[row], |stage| {
                ensure!(
                    stage != ReceiptStage::Prepared,
                    "owned stop before filesystem receipt intent"
                );
                Ok(())
            })
            .await
            .is_err()
    );
    online.close(&mut f.db).await?;
    ensure!(
        commander_plan_generation_abort(&mut f.db, &f.root, &f.limits, &[empty, partial])
            .await
            .is_err()
    );
    let online = OnlineArchive::open(&mut f.db, &f.root, &f.authority).await?;
    online.recover(&mut f.db).await?;
    online.close(&mut f.db).await?;
    let plan =
        commander_plan_generation_abort(&mut f.db, &f.root, &f.limits, &[empty, partial]).await?;
    let facts = f.facts().await?;
    let login = format!("{}_abort_untrusted", f.database.name());
    sqlx::raw_sql(&format!("CREATE ROLE {login} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;CREATE SCHEMA abort_review;CREATE FUNCTION abort_review.invoke(p jsonb) RETURNS jsonb LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$ SELECT edda_commander.generation_abort(p) $$;REVOKE ALL ON FUNCTION abort_review.invoke(jsonb) FROM PUBLIC;GRANT USAGE ON SCHEMA abort_review TO {login};GRANT EXECUTE ON FUNCTION abort_review.invoke(jsonb) TO {login}")).execute(&mut f.db).await?;
    let mut service = PgConnection::connect_with(&f.database.options().username(&login)).await?;
    let error = sqlx::query("SELECT abort_review.invoke($1)")
        .bind(serde_json::to_value(&plan)?)
        .execute(&mut service)
        .await
        .err()
        .context("operator definer accepted an untrusted session")?;
    ensure!(
        error
            .to_string()
            .contains("current and session operator authority")
    );
    service.close().await?;
    sqlx::query("DROP SCHEMA abort_review CASCADE")
        .execute(&mut f.db)
        .await?;
    ensure!(f.facts().await? == facts);
    ensure!(generation_usage(&mut f.db).await?.aborted_generations == Some(0));
    f.cluster.assert_storage_bound()?;
    Ok(())
}
#[tokio::test]
#[ignore = "explicit owned empty/partial abandoned builds, CAS, capacity, roles and caller-transaction proof"]
async fn abort_preserves_identity_checkpoint_proofs_and_raw_while_releasing_only_resident_slots()
-> Result<()> {
    let mut f = Fixture::new().await?;
    let (empty, partial) = f.builds().await?;
    ensure!(new_generation(&mut f.db, 1, 1).await.is_err());
    let facts = f.facts().await?;
    let files = private::Archive {
        path: f.root.clone(),
        collector: "abort".into(),
        stream: "abort-stream".into(),
    }
    .hashes()?;
    ensure!(
        commander_plan_generation_abort(
            &mut f.db,
            &f.root,
            &f.limits,
            &[f.authority.generation_id]
        )
        .await
        .is_err()
    );
    ensure!(
        commander_plan_generation_abort(&mut f.db, &f.root, &f.limits, &[f.retired])
            .await
            .is_err()
    );
    ensure!(
        commander_plan_generation_abort(&mut f.db, &f.root, &f.limits, &[empty, empty])
            .await
            .is_err()
    );
    let stale =
        commander_plan_generation_abort(&mut f.db, &f.root, &f.limits, &[empty, partial]).await?;
    let status = commander_generation_lifecycle_status(&mut f.db, &f.root, &f.limits).await?;
    commander_configure_generation_policy(
        &mut f.db,
        &f.root,
        &f.limits,
        &GenerationPolicyRequest {
            version: 1,
            fence: status.fence,
            resident_limit: 4,
            metadata_limit: 8,
        },
    )
    .await?;
    ensure!(
        commander_abort_building_generations(&mut f.db, &f.root, &f.limits, &stale)
            .await
            .is_err()
    );
    let stale = commander_plan_generation_abort(&mut f.db, &f.root, &f.limits, &[partial]).await?;
    let full = read_generation(&mut f.db, f.authority.generation_id)
        .await?
        .context("active absent")?;
    save_projection(
        &mut f.db,
        partial,
        1,
        &full.prefix_sha256,
        &full.projection,
        &f.profile.checkpoint,
    )
    .await?;
    ensure!(
        commander_abort_building_generations(&mut f.db, &f.root, &f.limits, &stale)
            .await
            .is_err()
    );
    let plan =
        commander_plan_generation_abort(&mut f.db, &f.root, &f.limits, &[empty, partial]).await?;
    ensure!(
        plan.candidates
            .iter()
            .any(|c| c.generation_id == empty && c.checkpoint.is_none())
    );
    ensure!(plan.candidates.iter().any(|c| {
        c.generation_id == partial
            && c.checkpoint
                .as_ref()
                .is_some_and(|p| p.processed_through == "2")
    }));
    let proof:Value=sqlx::query_scalar("SELECT pg_catalog.to_jsonb(c)-'state_bytes'-'payload_state' FROM edda_commander.checkpoint c WHERE generation_id=$1::text::uuid").bind(partial.to_string()).fetch_one(&mut f.db).await?;
    let mut bad = plan.clone();
    bad.sha256 = "0".repeat(64);
    ensure!(
        commander_abort_building_generations(&mut f.db, &f.root, &f.limits, &bad)
            .await
            .is_err()
    );
    let login = format!("{}_abort_reader", f.database.name());
    authorize_commander_login(
        &mut f.db,
        &login,
        CommanderCapability::Reader,
        f.profile.profile_id,
    )
    .await?;
    let mut reader = PgConnection::connect_with(&f.database.options().username(&login)).await?;
    ensure!(
        commander_plan_generation_abort(&mut reader, &f.root.join("absent"), &f.limits, &[empty])
            .await
            .is_err()
    );
    ensure!(
        sqlx::query("SELECT edda_commander.generation_abort($1)")
            .bind(serde_json::to_value(&plan)?)
            .execute(&mut reader)
            .await
            .is_err()
    );
    reader.close().await?;
    sqlx::query(&format!("SET ROLE {}", f.roles.owner))
        .execute(&mut f.db)
        .await?;
    ensure!(
        commander_plan_generation_abort(&mut f.db, &f.root.join("absent"), &f.limits, &[empty])
            .await
            .is_err()
    );
    ensure!(
        sqlx::query("SELECT edda_commander.generation_abort($1)")
            .bind(serde_json::to_value(&plan)?)
            .execute(&mut f.db)
            .await
            .is_err()
    );
    sqlx::query("RESET ROLE").execute(&mut f.db).await?;
    sqlx::query("CREATE TEMP TABLE sentinel(value integer) ON COMMIT PRESERVE ROWS")
        .execute(&mut f.db)
        .await?;
    sqlx::query("BEGIN").execute(&mut f.db).await?;
    sqlx::query("INSERT INTO sentinel VALUES(1)")
        .execute(&mut f.db)
        .await?;
    ensure!(
        commander_abort_building_generations(&mut f.db, &f.root, &f.limits, &plan)
            .await
            .is_err()
    );
    sqlx::query("ROLLBACK").execute(&mut f.db).await?;
    ensure!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sentinel")
            .fetch_one(&mut f.db)
            .await?
            == 0
    );
    let result = commander_abort_building_generations(&mut f.db, &f.root, &f.limits, &plan).await?;
    ensure!(result["newly_aborted"] == 2 && result["physical_reclamation_estimate"].is_null());
    ensure!(
        commander_abort_building_generations(&mut f.db, &f.root, &f.limits, &plan).await?["status"]
            == "coalesced"
    );
    let after:Value=sqlx::query_scalar("SELECT pg_catalog.to_jsonb(c)-'state_bytes'-'payload_state' FROM edda_commander.checkpoint c WHERE generation_id=$1::text::uuid").bind(partial.to_string()).fetch_one(&mut f.db).await?;
    ensure!(proof == after);
    ensure!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM edda_commander.checkpoint WHERE generation_id=$1::text::uuid"
        )
        .bind(empty.to_string())
        .fetch_one(&mut f.db)
        .await?
            == 0
    );
    for id in [empty, partial] {
        ensure!(read_generation(&mut f.db, id).await.is_err());
        ensure!(replay_generation(&mut f.db, &f.root, id, 60).await.is_err());
        ensure!(
            sqlx::query(
                "UPDATE edda_commander.generation SET state='building' WHERE id=$1::text::uuid"
            )
            .bind(id.to_string())
            .execute(&mut f.db)
            .await
            .is_err()
        );
    }
    ensure!(
        save_projection(
            &mut f.db,
            partial,
            2,
            &full.prefix_sha256,
            &full.projection,
            &f.profile.checkpoint
        )
        .await
        .is_err()
    );
    ensure!(f.facts().await? == facts);
    ensure!(
        private::Archive {
            path: f.root.clone(),
            collector: "abort".into(),
            stream: "abort-stream".into()
        }
        .hashes()?
            == files
    );
    let usage = generation_usage(&mut f.db).await?;
    ensure!(
        usage.total_metadata == 4
            && usage.resident_generations == 2
            && usage.aborted_generations == Some(2)
    );
    let a = new_generation(&mut f.db, 1, 1).await?;
    let b = new_generation(&mut f.db, 1, 1).await?;
    ensure!(a != empty && b != partial && new_generation(&mut f.db, 1, 1).await.is_err());
    f.cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit owned pg_dump/restore/rebind retains empty and partial aborted build lineage"]
async fn backup_v3_restores_aborted_metadata_and_rebinds_without_resurrecting_payloads()
-> Result<()> {
    let mut f = Fixture::new().await?;
    let (empty, partial) = f.builds().await?;
    let plan =
        commander_plan_generation_abort(&mut f.db, &f.root, &f.limits, &[empty, partial]).await?;
    commander_abort_building_generations(&mut f.db, &f.root, &f.limits, &plan).await?;
    let history:Value=sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('generations',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(g) ORDER BY id) FROM edda_commander.generation g),'checkpoints',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(c) ORDER BY generation_id) FROM edda_commander.checkpoint c))").fetch_one(&mut f.db).await?;
    let bundle = f.cluster.root().join("bundle");
    let local = f.local();
    backup(
        &mut f.db,
        &BackupOptions {
            local,
            archive_dir: f.root.clone(),
            output_dir: bundle.clone(),
            limits: BackupLimits::default(),
        },
    )
    .await?;
    let manifest: Value = serde_json::from_slice(&fs::read(bundle.join("manifest.json"))?)?;
    let snap: BackupSnapshot = serde_json::from_value(manifest["commander"].clone())?;
    snap.validate()?;
    ensure!(
        snap.version == 3
            && snap.aborted_generation_count == Some(2)
            && snap.generation_count == 4
            && snap.resident_generation_count == Some(2)
    );
    let target = IsolatedPostgres::start().await?;
    let target_db = target.create_database().await?;
    let mut restored = target_db.connect().await?;
    let root = target.root().join("restored");
    restore(
        &mut restored,
        &RestoreOptions {
            local: LocalTools {
                bin_dir: target.bin_dir().into(),
                socket_dir: target.socket_dir(),
                same_host_untunneled_unix_socket: true,
            },
            bundle_dir: bundle,
            archive_dir: root.clone(),
            limits: BackupLimits::default(),
        },
    )
    .await?;
    let after:Value=sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('generations',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(g) ORDER BY id) FROM edda_commander.generation g),'checkpoints',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(c) ORDER BY generation_id) FROM edda_commander.checkpoint c))").fetch_one(&mut restored).await?;
    ensure!(after == history);
    let q = fs::read(root.join(".restore-incomplete"))?;
    let rebound =
        edda_runtime::rebind_commander_physical(&mut restored, &root, &f.authority, &q, &f.limits)
            .await?;
    ensure!(
        rebound.authority.authority_id != f.authority.authority_id
            && rebound.authority.generation_id != f.authority.generation_id
    );
    let usage = generation_usage(&mut restored).await?;
    ensure!(
        usage.total_metadata == 5
            && usage.resident_generations == 3
            && usage.aborted_generations == Some(2)
    );
    for id in [empty, partial] {
        ensure!(read_generation(&mut restored, id).await.is_err());
    }
    let context = read_runtime_context(&mut restored, &f.profile.checkpoint)
        .await?
        .context("active checkpoint missing")?;
    ensure!(
        context.projection.material_inventory["Raw"]["polonium"] == 13
            && context.projection.processed_through == 2
    );
    for role in [
        &f.roles.owner,
        &f.roles.ingest,
        &f.roles.reader,
        &f.roles.interest,
    ] {
        ensure!(
            !sqlx::query_scalar::<_, bool>(
                "SELECT rolcanlogin FROM pg_catalog.pg_roles WHERE rolname=$1"
            )
            .bind(role)
            .fetch_one(&mut restored)
            .await?
        );
        ensure!(!sqlx::query_scalar::<_,bool>("SELECT pg_catalog.has_database_privilege($1,pg_catalog.current_database(),'CONNECT')").bind(role).fetch_one(&mut restored).await?);
    }
    target.assert_storage_bound()?;
    f.cluster.assert_storage_bound()?;
    Ok(())
}
