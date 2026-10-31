//! Operator helpers must preserve caller-owned transactions and their rollback.
#![cfg(unix)]
#[path = "../../edda-private-journal/tests/support/mod.rs"]
mod private;
use anyhow::{Result, ensure};
use edda_commander::{CheckpointBounds, CommanderProfile, CommanderRoles, StoredRecord};
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::{JournalRecord, event_id};
use edda_runtime::RoleSet;
use edda_test_support::IsolatedPostgres;
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use std::{
    fs::{self, File},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

struct Fixture {
    _cluster: IsolatedPostgres,
    db: PgConnection,
    roles: RoleSet,
    root: PathBuf,
    lock: File,
}
async fn fixture() -> Result<Fixture> {
    let cluster = IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    let roles = RoleSet::with_prefix(database.name());
    edda_runtime::configure_roles(&mut db, &roles).await?;
    let profile = CommanderProfile {
        profile_id: uuid::Uuid::new_v4(),
        commander_id: CommanderId::new("synthetic")?,
        collector_id: CollectorId::new("operator-review")?,
        stream_id: "operator-stream".into(),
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
            max_warning_codes: 64,
        },
    };
    edda_runtime::configure_commander_profile(
        &mut db,
        &profile,
        &CommanderRoles::with_prefix(database.name()),
    )
    .await?;
    let archive =
        private::Archive::new(cluster.root(), "raw", "operator-review", "operator-stream")?;
    for path in [
        &archive.path,
        &archive.path.join("records"),
        &archive.path.join("batches"),
    ] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    private::private_write(&archive.path.join("store.lock"), b"")?;
    let raw_line="{\"event\":\"Location\",\"StarSystem\":\"PRIVATE operator review\",\"SystemAddress\":42,\"StarPos\":[1,2,3]}\n".to_owned();
    let stored = StoredRecord {
        record: JournalRecord {
            sequence: 1,
            event_id: event_id("operator-file", 0, &raw_line),
            file_id: "operator-file".into(),
            byte_offset: 0,
            raw_line,
        },
        received_at_unix: 100,
    };
    private::private_write(&archive.legacy_path(1), &serde_json::to_vec(&stored)?)?;
    edda_commander::bootstrap_archive(&mut db, &archive.path, 60).await?;
    let generation = edda_commander::new_generation(&mut db, 1, 1).await?;
    edda_commander::replay_generation(&mut db, &archive.path, generation, 60).await?;
    edda_commander::activate_runtime_generation(&mut db, generation, None).await?;
    edda_commander::prepare_api(&mut db, &archive.path, 60).await?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(archive.path.join("store.lock"))?;
    lock.try_lock()?;
    sqlx::query("CREATE TEMP TABLE operator_outer_sentinel(value integer) ON COMMIT PRESERVE ROWS")
        .execute(&mut db)
        .await?;
    Ok(Fixture {
        _cluster: cluster,
        db,
        roles,
        root: archive.path,
        lock,
    })
}
#[derive(Clone, Copy, Debug)]
enum Action {
    CommanderBackupAudit,
    RuntimeRoleAudit,
    RuntimeConfigure,
    RuntimeMigrate,
}
async fn action(
    db: &mut PgConnection,
    roles: &RoleSet,
    root: &Path,
    lock: &File,
    action: Action,
) -> Result<()> {
    match action {
        Action::CommanderBackupAudit => {
            edda_commander::verify_backup_archive(db, root, lock, 100, 100, 2097152, 60, None)
                .await?;
        }
        Action::RuntimeRoleAudit => {
            edda_runtime::verify_bound_configuration(db, roles).await?;
        }
        Action::RuntimeConfigure => {
            edda_runtime::configure_roles(db, roles).await?;
        }
        Action::RuntimeMigrate => edda_runtime::migrate(db).await?,
    }
    Ok(())
}
async fn inventory(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT pg_catalog.jsonb_build_object('runtime_binding',(SELECT pg_catalog.to_jsonb(t) FROM edda_runtime.role_binding t),'authority',(SELECT pg_catalog.to_jsonb(t) FROM edda_commander.api_authority t),'progress',(SELECT pg_catalog.to_jsonb(t) FROM edda_commander.progress t),'checkpoint',(SELECT pg_catalog.jsonb_agg(pg_catalog.to_jsonb(t) ORDER BY generation_id) FROM edda_commander.checkpoint t),'functions',(SELECT pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(n.nspname,p.proname,p.proowner,p.proacl,p.proconfig) ORDER BY n.nspname,p.proname,p.oid) FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname LIKE 'edda_%'),'roles',(SELECT pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(rolname,rolcanlogin,rolsuper,rolcreatedb,rolcreaterole,rolreplication,rolbypassrls,rolconfig) ORDER BY rolname) FROM pg_catalog.pg_roles WHERE rolname LIKE 'edda_%'))").fetch_one(db).await?)
}
async fn rows(db: &mut PgConnection) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT count(*) FROM operator_outer_sentinel")
            .fetch_one(db)
            .await?,
    )
}
async fn raw_transaction(db: &mut PgConnection) -> Result<(String, bool)> {
    Ok(sqlx::query_as("SELECT l.virtualtransaction::pg_catalog.text,pg_catalog.current_setting('transaction_read_only')='on' FROM pg_catalog.pg_locks l WHERE l.pid=pg_catalog.pg_backend_pid() AND l.locktype='virtualxid' AND l.mode='ExclusiveLock' AND l.granted").fetch_one(db).await?)
}

#[tokio::test]
#[ignore = "explicit isolated operator backup/role helper raw-BEGIN transaction integrity"]
async fn raw_begin_is_refused_without_implicit_caller_commit_or_owned_state_changes() -> Result<()>
{
    let mut f = fixture().await?;
    let mut failures = Vec::new();
    let marker = fs::read(f.root.join(".commander-authority"))?;
    for kind in [
        Action::CommanderBackupAudit,
        Action::RuntimeRoleAudit,
        Action::RuntimeConfigure,
        Action::RuntimeMigrate,
    ] {
        let before = inventory(&mut f.db).await?;
        sqlx::query("BEGIN").execute(&mut f.db).await?;
        sqlx::query("INSERT INTO operator_outer_sentinel VALUES(1)")
            .execute(&mut f.db)
            .await?;
        let result = action(&mut f.db, &f.roles, &f.root, &f.lock, kind).await;
        sqlx::query("ROLLBACK").execute(&mut f.db).await?;
        let count = rows(&mut f.db).await?;
        let changed = inventory(&mut f.db).await? != before;
        if result.is_ok() || count != 0 || changed {
            failures.push(format!(
                "{kind:?}: accepted={}, committed_rows={count}, sql_changed={changed}",
                result.is_ok()
            ));
        }
        sqlx::query("DELETE FROM operator_outer_sentinel")
            .execute(&mut f.db)
            .await?;
        ensure!(fs::read(f.root.join(".commander-authority"))? == marker);
        let before = inventory(&mut f.db).await?;
        sqlx::query("BEGIN READ ONLY").execute(&mut f.db).await?;
        let transaction = raw_transaction(&mut f.db).await?;
        ensure!(transaction.1);
        let result = action(&mut f.db, &f.roles, &f.root, &f.lock, kind).await;
        let retained = raw_transaction(&mut f.db).await;
        sqlx::query("ROLLBACK").execute(&mut f.db).await?;
        if result.is_ok()
            || retained.as_ref().ok() != Some(&transaction)
            || inventory(&mut f.db).await? != before
        {
            failures.push(format!(
                "{kind:?}: read-only raw BEGIN accepted or ended caller transaction"
            ));
        }
    }
    f._cluster.assert_storage_bound()?;
    ensure!(
        failures.is_empty(),
        "raw caller transaction boundary failed: {failures:?}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated operator helper idle/typed nested transaction compatibility"]
async fn idle_and_typed_sqlx_outer_transactions_keep_supported_composition_and_rollback()
-> Result<()> {
    let mut f = fixture().await?;
    for kind in [
        Action::CommanderBackupAudit,
        Action::RuntimeRoleAudit,
        Action::RuntimeConfigure,
        Action::RuntimeMigrate,
    ] {
        action(&mut f.db, &f.roles, &f.root, &f.lock, kind).await?;
        let before = inventory(&mut f.db).await?;
        let mut tx = f.db.begin().await?;
        sqlx::query("INSERT INTO operator_outer_sentinel VALUES(2)")
            .execute(&mut *tx)
            .await?;
        action(&mut tx, &f.roles, &f.root, &f.lock, kind).await?;
        ensure!(
            rows(&mut tx).await? == 1,
            "{kind:?} lost caller's uncommitted row"
        );
        tx.rollback().await?;
        ensure!(
            rows(&mut f.db).await? == 0,
            "{kind:?} committed the typed caller transaction"
        );
        ensure!(
            inventory(&mut f.db).await? == before,
            "{kind:?} failed typed caller rollback"
        );
    }
    f._cluster.assert_storage_bound()?;
    Ok(())
}

async fn workflow(db: &mut PgConnection, root: &Path, restoring: bool) -> Result<()> {
    use edda_runtime::backup::{
        BackupLimits, BackupOptions, LocalTools, RestoreOptions, backup, restore,
    };
    let local = LocalTools {
        bin_dir: root.join("absent-tools"),
        socket_dir: root.join("absent-socket"),
        same_host_untunneled_unix_socket: true,
    };
    if restoring {
        restore(
            db,
            &RestoreOptions {
                local,
                bundle_dir: root.join("absent-bundle"),
                archive_dir: root.join("restored-output"),
                limits: BackupLimits::default(),
            },
        )
        .await?;
    } else {
        backup(
            db,
            &BackupOptions {
                local,
                archive_dir: root.join("absent-archive"),
                output_dir: root.join("backup-output"),
                limits: BackupLimits::default(),
            },
        )
        .await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated top-level filesystem workflow refuses tracked and raw outer transactions before IO"]
async fn filesystem_workflows_require_idle_before_tools_paths_or_caller_commit() -> Result<()> {
    let mut f = fixture().await?;
    let output = f._cluster.root().join("nonexistent-workflow-inputs");
    let before = inventory(&mut f.db).await?;
    for restoring in [false, true] {
        let expected = if restoring {
            "restore requires its own idle SQL connection"
        } else {
            "backup requires its own idle SQL connection"
        };
        let mut tx = f.db.begin().await?;
        sqlx::query("INSERT INTO operator_outer_sentinel VALUES(3)")
            .execute(&mut *tx)
            .await?;
        let transaction = raw_transaction(&mut tx).await?;
        let result = workflow(&mut tx, &output, restoring).await;
        ensure!(
            result
                .as_ref()
                .err()
                .is_some_and(|e| e.to_string() == expected),
            "wrong early workflow refusal: {result:?}"
        );
        ensure!(raw_transaction(&mut tx).await? == transaction && rows(&mut tx).await? == 1);
        tx.rollback().await?;
        ensure!(rows(&mut f.db).await? == 0);
        sqlx::query("BEGIN").execute(&mut f.db).await?;
        sqlx::query("INSERT INTO operator_outer_sentinel VALUES(4)")
            .execute(&mut f.db)
            .await?;
        let transaction = raw_transaction(&mut f.db).await?;
        let result = workflow(&mut f.db, &output, restoring).await;
        let retained = raw_transaction(&mut f.db).await?;
        sqlx::query("ROLLBACK").execute(&mut f.db).await?;
        ensure!(
            result
                .as_ref()
                .err()
                .is_some_and(|e| e.to_string() == expected),
            "wrong early raw workflow refusal: {result:?}"
        );
        ensure!(retained == transaction && rows(&mut f.db).await? == 0);
        ensure!(inventory(&mut f.db).await? == before && !output.exists());
    }
    f._cluster.assert_storage_bound()?;
    Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated storage report preserves caller transaction boundaries"]
async fn storage_snapshot_requires_idle_and_never_ends_a_caller_transaction() -> Result<()> {
    let mut f = fixture().await?;
    let before = inventory(&mut f.db).await?;
    let mut tx = f.db.begin().await?;
    sqlx::query("INSERT INTO operator_outer_sentinel VALUES(5)")
        .execute(&mut *tx)
        .await?;
    ensure!(edda_runtime::storage(&mut tx, false).await.is_err());
    ensure!(rows(&mut tx).await? == 1);
    tx.rollback().await?;
    ensure!(rows(&mut f.db).await? == 0);
    sqlx::query("BEGIN READ ONLY").execute(&mut f.db).await?;
    let transaction = raw_transaction(&mut f.db).await?;
    ensure!(edda_runtime::storage(&mut f.db, false).await.is_err());
    ensure!(raw_transaction(&mut f.db).await? == transaction);
    sqlx::query("ROLLBACK").execute(&mut f.db).await?;
    let report = edda_runtime::storage(&mut f.db, false).await?;
    ensure!(report["scope"] == "operator_only" && inventory(&mut f.db).await? == before);
    f._cluster.assert_storage_bound()?;
    Ok(())
}
