//! Explicit quiesced backups. This never stops services or activates a restore.
use crate::RoleSet;
use anyhow::{Context, Result, ensure};
use edda_commander::BackupSnapshot;
use edda_private_journal::ArchiveIndex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
mod companion;
mod files;
mod roles;
mod service_connect;
mod tools;
pub use service_connect::{CommanderServiceConnect, ServiceConnectLogin};
async fn metadata_scope(db: &mut PgConnection) -> Result<sqlx::Transaction<'_, sqlx::Postgres>> {
    edda_pg_session::ensure_typed_or_idle_connection(db)
        .await
        .map_err(|_| {
            anyhow::anyhow!("backup metadata requires an idle connection or SQLx-owned transaction")
        })?;
    let mut tx = db.begin().await?;
    sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout='10s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout='2s'")
        .execute(&mut *tx)
        .await?;
    let origin: bool = sqlx::query_scalar(
        "SELECT pg_catalog.current_setting('session_replication_role')='origin'",
    )
    .fetch_one(&mut *tx)
    .await?;
    ensure!(origin, "backup/restore requires origin trigger mode");
    Ok(tx)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupLimits {
    pub max_database_bytes: u64,
    pub max_dump_bytes: u64,
    pub max_archive_bytes: u64,
    pub max_file_bytes: u64,
    pub max_files: u32,
    pub max_records: u32,
    pub tool_seconds: u32,
    pub min_free_bytes: u64,
    pub restore_growth_factor: u32,
}
impl Default for BackupLimits {
    fn default() -> Self {
        Self {
            max_database_bytes: 256 * 1024 * 1024,
            max_dump_bytes: 128 * 1024 * 1024,
            max_archive_bytes: 64 * 1024 * 1024,
            max_file_bytes: 16 * 1024 * 1024,
            max_files: 4096,
            max_records: 100000,
            tool_seconds: 60,
            min_free_bytes: 64 * 1024 * 1024,
            restore_growth_factor: 4,
        }
    }
}
impl BackupLimits {
    fn validate(&self) -> Result<()> {
        ensure!(
            (1048576..=137438953472).contains(&self.max_database_bytes)
                && (1048576..=137438953472).contains(&self.max_dump_bytes)
                && (1..=137438953472).contains(&self.max_archive_bytes)
                && (1..=67108864).contains(&self.max_file_bytes)
                && (1..=32768).contains(&self.max_files)
                && (1..=1000000).contains(&self.max_records)
                && (1..=60).contains(&self.tool_seconds),
            "invalid explicit finite backup limits"
        );
        ensure!(
            (1..=1099511627776).contains(&self.min_free_bytes)
                && (1..=16).contains(&self.restore_growth_factor),
            "invalid explicit finite backup limits"
        );
        Ok(())
    }
}
#[derive(Debug, Clone)]
pub struct LocalTools {
    pub bin_dir: PathBuf,
    pub socket_dir: PathBuf,
    pub same_host_untunneled_unix_socket: bool,
}
pub struct BackupOptions {
    pub local: LocalTools,
    pub archive_dir: PathBuf,
    pub output_dir: PathBuf,
    pub limits: BackupLimits,
}
pub struct RestoreOptions {
    pub local: LocalTools,
    pub bundle_dir: PathBuf,
    pub archive_dir: PathBuf,
    pub limits: BackupLimits,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    bytes: u64,
    sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Migration {
    version: i32,
    sha256: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format_version: u32,
    backup_id: uuid::Uuid,
    source_database: String,
    source_operator: String,
    source_system_identifier: String,
    postgres_major: u32,
    exported_snapshot: String,
    roles: RoleSet,
    source_reader_login: bool,
    database_bytes: u64,
    catalog_generation: i64,
    migrations: Vec<Migration>,
    #[serde(default)]
    broad: Option<edda_ingestion::broad_restore::Snapshot>,
    #[serde(default)]
    commander: Option<BackupSnapshot>,
    mirror: Value,
    raw_records: u64,
    database: Entry,
    archive: Vec<Entry>,
    limits: BackupLimits,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_service_connect: Option<CommanderServiceConnect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    companion: Option<companion::Snapshot>,
}
fn digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn parent(path: &Path) -> Result<&Path> {
    path.parent()
        .filter(|v| !v.as_os_str().is_empty())
        .context("explicit private parent directory required")
}
async fn migrations(db: &mut PgConnection) -> Result<Vec<Migration>> {
    let rows = sqlx::query(
        "SELECT version,sha256 FROM edda_catalog.schema_migration ORDER BY version LIMIT 65",
    )
    .fetch_all(db)
    .await?;
    ensure!(rows.len() <= 64, "backup migration manifest exceeds bound");
    rows.into_iter()
        .map(|row| {
            let m = Migration {
                version: row.get("version"),
                sha256: row.get("sha256"),
            };
            ensure!(
                m.version > 0 && digest(&m.sha256),
                "invalid migration manifest"
            );
            Ok(m)
        })
        .collect()
}
async fn alone(db: &mut PgConnection) -> Result<()> {
    let mut tx = metadata_scope(db).await?;
    let count:i64=sqlx::query_scalar("SELECT count(*) FROM pg_catalog.pg_stat_activity WHERE datname=pg_catalog.current_database() AND pid<>pg_catalog.pg_backend_pid() AND backend_type='client backend'").fetch_one(&mut *tx).await?;
    ensure!(
        count == 0,
        "quiesced backup/restore requires all other database clients to be disconnected"
    );
    tx.commit().await?;
    Ok(())
}
fn archive_lock(path: &Path) -> Result<File> {
    files::directory(path)?;
    let path = path.join("store.lock");
    files::regular(&path, 0)?;
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    file.try_lock()
        .context("raw archive is active; stop it explicitly before backup")?;
    Ok(file)
}

async fn commander_present(db: &mut PgConnection) -> Result<bool> {
    let mut tx = metadata_scope(db).await?;
    let present =
        sqlx::query_scalar("SELECT pg_catalog.to_regnamespace('edda_commander') IS NOT NULL")
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(present)
}
async fn commander_snapshot(
    db: &mut PgConnection,
    path: &Path,
    lock: &File,
    limits: &BackupLimits,
    marker: Option<&[u8]>,
) -> Result<BackupSnapshot> {
    edda_commander::verify_backup_archive(
        db,
        path,
        lock,
        limits.max_files,
        limits.max_records,
        limits.max_archive_bytes,
        limits.tool_seconds,
        marker,
    )
    .await
}
async fn commander_role_audit(db: &mut PgConnection, expected: &BackupSnapshot) -> Result<()> {
    let status = crate::audit_commander_profile(db).await?;
    ensure!(
        serde_json::from_value::<edda_commander::CommanderRoles>(status["roles"].clone())?
            == expected.roles
            && status["profile_id"] == expected.profile.profile_id.to_string(),
        "commander role binding differs from backup authority"
    );
    Ok(())
}
async fn mirror_snapshot(
    db: &mut PgConnection,
    path: &Path,
    limits: &BackupLimits,
) -> Result<(u64, Value)> {
    let archive = ArchiveIndex::scan(path, limits.max_records as usize)?;
    let count = archive.source_records() as u64;
    let mirror = edda_private_journal::verify_archive_mirror(db, &archive).await?;
    Ok((count, mirror))
}
async fn verify_copied_commander(
    db: &mut PgConnection,
    path: &Path,
    limits: &BackupLimits,
    expected: &BackupSnapshot,
    id: uuid::Uuid,
) -> Result<()> {
    let lock_path = path.join("store.lock");
    let marker_path = path.join(".restore-incomplete");
    let lock = files::private_file(&lock_path)?;
    lock.try_lock()?;
    let marker = format!("edda-copy-verification-v1:{id}\n");
    let mut marker_file = files::private_file(&marker_path)?;
    marker_file.write_all(marker.as_bytes())?;
    marker_file.sync_all()?;
    files::sync(path)?;
    ensure!(
        commander_snapshot(db, path, &lock, limits, Some(marker.as_bytes())).await? == *expected,
        "copied commander authority differs from SQL snapshot"
    );
    // These two files were created only in our unpublished private staging tree.
    ensure!(
        fs::read(&marker_path)? == marker.as_bytes(),
        "owned copy-verification marker changed"
    );
    fs::remove_file(marker_path)?;
    fs::remove_file(lock_path)?;
    files::sync(path)?;
    Ok(())
}

pub async fn backup(db: &mut PgConnection, options: &BackupOptions) -> Result<Value> {
    capture(db, options, None).await
}
/// Explicit source-only permission to exclude audited service CONNECT grants.
/// Restored role identities, memberships and database access remain closed.
pub async fn backup_with_commander_service_connect(
    db: &mut PgConnection,
    options: &BackupOptions,
    authorization: &CommanderServiceConnect,
) -> Result<Value> {
    authorization.validate()?;
    capture(db, options, Some(authorization)).await
}
pub async fn backup_with_commander_service_connect_file(
    db: &mut PgConnection,
    options: &BackupOptions,
    path: &Path,
) -> Result<Value> {
    edda_pg_session::ensure_idle_connection(db).await?;
    crate::audit_commander_profile(db).await?;
    let authorization = service_connect::read(path)?;
    backup_with_commander_service_connect(db, options, &authorization).await
}
async fn capture(
    db: &mut PgConnection,
    options: &BackupOptions,
    service_connect: Option<&CommanderServiceConnect>,
) -> Result<Value> {
    options.limits.validate()?;
    edda_pg_session::ensure_idle_connection(db)
        .await
        .map_err(|_| anyhow::anyhow!("backup requires its own idle SQL connection"))?;
    ensure!(
        files::absent(&options.output_dir)?,
        "backup output already exists; never replaced"
    );
    let endpoint = tools::Endpoint::read(db, &options.local).await?;
    let has_commander = commander_present(db).await?;
    ensure!(
        service_connect.is_none() || has_commander,
        "service-CONNECT capture requires a prepared commander authority"
    );
    let archive_lock = archive_lock(&options.archive_dir)?;
    if has_commander {
        files::paths_with_authority(&options.archive_dir, &options.limits, true)?;
    } else {
        files::paths(&options.archive_dir, &options.limits)?;
    }
    files::space_preflight(parent(&options.output_dir)?, None, &options.limits)?;
    let temp = files::Temp::new(parent(&options.output_dir)?)?;
    tools::versions(&endpoint, &temp.path).await?;
    alone(db).await?;
    let backup_id = uuid::Uuid::new_v4();
    let bundle = temp.path.join("bundle");
    let mut snapshot = db.begin().await?;
    let capture = async {
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *snapshot)
            .await?;
        sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp")
            .execute(&mut *snapshot)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='30s'")
            .execute(&mut *snapshot)
            .await?;
        sqlx::query("SET LOCAL lock_timeout='2s'")
            .execute(&mut *snapshot)
            .await?;
        sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8)")
            .execute(&mut *snapshot)
            .await?;
        let readiness = edda_ingestion::restore_source_readiness(&mut snapshot).await?;
        let broad = edda_ingestion::broad_restore::snapshot(&mut snapshot).await?;
        let commander = if has_commander {
            Some(
                commander_snapshot(
                    &mut snapshot,
                    &options.archive_dir,
                    &archive_lock,
                    &options.limits,
                    None,
                )
                .await?,
            )
        } else {
            None
        };
        let companion = companion::snapshot(
            &options.archive_dir,
            &options.limits,
            commander
                .as_ref()
                .map(|snapshot| snapshot.profile.collector_id.as_str()),
        )?;
        ensure!(
            readiness["quiescent"] == true,
            "backup has active leases/attempts/acquisition commitments"
        );
        let services = if let Some(authorization) = service_connect {
            service_connect::audit(
                &mut snapshot,
                authorization,
                commander.as_ref().unwrap(),
                &endpoint,
            )
            .await?
        } else {
            Vec::new()
        };
        let (roles, reader_login) = if let Some(commander) = &commander {
            roles::read_scoped_for_capture(
                &mut snapshot,
                &endpoint,
                Some(&commander.roles),
                &services,
            )
            .await?
        } else {
            roles::read(&mut snapshot, &endpoint).await?
        };
        let audit = crate::verify_bound_configuration(&mut snapshot, &roles).await?;
        ensure!(
            audit["reader_login"] == reader_login,
            "backup role audit changed"
        );
        if let Some(commander) = &commander {
            commander_role_audit(&mut snapshot, commander).await?;
            if let Some(authorization) = service_connect {
                authorization.validate_manifest(commander, &roles, &endpoint.operator)?;
            }
        }
        let needs_index = commander.is_none()
            || edda_private_journal::archive_mirror_present(&mut snapshot).await?;
        let (raw_records, mirror) = if needs_index {
            let (count, mirror) =
                mirror_snapshot(&mut snapshot, &options.archive_dir, &options.limits).await?;
            if let Some(commander) = &commander {
                ensure!(
                    count == commander.indexed_records,
                    "commander raw/mirror record count differs"
                );
            }
            (count, mirror)
        } else {
            (
                commander.as_ref().unwrap().indexed_records,
                json!({"present":false,"raw_authority":"filesystem_archive"}),
            )
        };
        ensure!(
            serde_json::to_vec(&mirror)?.len() <= 16384,
            "mirror report exceeds bound"
        );
        let database_bytes: i64 =
            sqlx::query_scalar("SELECT pg_catalog.pg_database_size(pg_catalog.current_database())")
                .fetch_one(&mut *snapshot)
                .await?;
        ensure!(
            database_bytes >= 0 && (database_bytes as u64) <= options.limits.max_database_bytes,
            "database exceeds explicit backup bound"
        );
        let generation = edda_catalog::catalog_generation(&mut snapshot).await?;
        let migration_list = migrations(&mut snapshot).await?;
        let exported: String = sqlx::query_scalar("SELECT pg_catalog.pg_export_snapshot()")
            .fetch_one(&mut *snapshot)
            .await?;
        ensure!(
            exported.len() <= 128 && exported.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'),
            "invalid exported snapshot identity"
        );
        files::private_dir(&bundle)?;
        let entries = if has_commander {
            files::copy_archive_with_authority(
                &options.archive_dir,
                &bundle.join("archive"),
                &options.limits,
                true,
            )?
        } else {
            files::copy_archive(
                &options.archive_dir,
                &bundle.join("archive"),
                &options.limits,
            )?
        };
        ensure!(
            companion::snapshot(
                &bundle.join("archive"),
                &options.limits,
                commander
                    .as_ref()
                    .map(|snapshot| snapshot.profile.collector_id.as_str())
            )? == companion,
            "copied companion authority differs from source"
        );
        if let Some(commander) = &commander {
            verify_copied_commander(
                &mut snapshot,
                &bundle.join("archive"),
                &options.limits,
                commander,
                backup_id,
            )
            .await?;
        }
        if needs_index {
            let (count, copied) =
                mirror_snapshot(&mut snapshot, &bundle.join("archive"), &options.limits).await?;
            ensure!(
                count == raw_records && copied == mirror,
                "copied raw authority does not match SQL snapshot"
            );
        }
        let mut command = endpoint.command("pg_dump")?;
        command
            .arg("--format=custom")
            .arg("--no-password")
            .arg("--lock-wait-timeout=2s")
            .arg("--snapshot")
            .arg(&exported)
            .arg("--dbname")
            .arg(&endpoint.database);
        let dump = bundle.join("database.dump");
        tools::run(
            command,
            &dump,
            &temp.path.join("dump.err"),
            options.limits.max_dump_bytes,
            u64::from(options.limits.tool_seconds),
        )
        .await?;
        if has_commander {
            files::verify_archive_with_authority(
                &options.archive_dir,
                &entries,
                &options.limits,
                true,
            )?;
        } else {
            files::verify_archive(&options.archive_dir, &entries, &options.limits)?;
        }
        let (bytes, sha256) = files::hash(&dump, options.limits.max_dump_bytes)?;
        ensure!(bytes > 0, "empty database backup refused");
        ensure!(
            companion::snapshot(
                &options.archive_dir,
                &options.limits,
                commander
                    .as_ref()
                    .map(|snapshot| snapshot.profile.collector_id.as_str())
            )? == companion,
            "source companion authority changed during capture"
        );
        let manifest = Manifest {
            format_version: if companion.is_some() {
                5
            } else if service_connect.is_some() {
                4
            } else {
                3
            },
            backup_id,
            source_database: endpoint.database,
            source_operator: endpoint.operator,
            source_system_identifier: endpoint.system,
            postgres_major: endpoint.major,
            exported_snapshot: exported,
            roles,
            source_reader_login: reader_login,
            database_bytes: database_bytes as u64,
            catalog_generation: generation,
            migrations: migration_list,
            broad: Some(broad),
            commander,
            mirror,
            raw_records,
            database: Entry {
                path: "database.dump".into(),
                bytes,
                sha256,
            },
            archive: entries,
            limits: options.limits.clone(),
            source_service_connect: service_connect.cloned(),
            companion,
        };
        let bytes = serde_json::to_vec_pretty(&manifest)?;
        ensure!(
            bytes.len() <= 8 * 1024 * 1024,
            "backup manifest exceeds bound"
        );
        let mut file = files::private_file(&bundle.join("manifest.json"))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        files::sync(&bundle)?;
        Ok::<Manifest, anyhow::Error>(manifest)
    }
    .await;
    let manifest = match capture {
        Ok(manifest) => {
            snapshot.commit().await?;
            manifest
        }
        Err(error) => {
            snapshot.rollback().await?;
            return Err(error);
        }
    };
    ensure!(
        files::absent(&options.output_dir)?,
        "backup output appeared during capture"
    );
    files::publish(&bundle, &options.output_dir)?;
    files::sync(parent(&options.output_dir)?)?;
    Ok(
        json!({"status":"backed_up","backup_id":manifest.backup_id,"database_bytes":manifest.database.bytes,"raw_records":manifest.raw_records,"raw_files":manifest.archive.iter().filter(|entry|!entry.path.starts_with("companion/")).count(),"archive_files":manifest.archive.len(),"quiesced":true,"ownership_and_acl_preserved":manifest.source_service_connect.is_none(),"managed_object_ownership_and_acl_preserved":true,"credentials_copied":false,"activated":false,
            "source_service_connect_excluded":manifest.source_service_connect.as_ref().map_or(0,|authorization|authorization.logins.len()),
            "source_service_connect_restored":false,
            "companion_directory_included":manifest.companion.is_some(),"companion_files":manifest.companion.as_ref().map_or(0,|state|state.files),"companion_bytes":manifest.companion.as_ref().map_or(0,|state|state.bytes),"market_history_files":manifest.companion.as_ref().and_then(|state|state.market_history.as_ref()).map_or(0,|history|history.files)}),
    )
}

fn read_manifest(root: &Path, limits: &BackupLimits) -> Result<Manifest> {
    files::directory(root)?;
    let path = root.join("manifest.json");
    files::regular(&path, 8 * 1024 * 1024)?;
    let mut bytes = vec![];
    File::open(path)?
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 8 * 1024 * 1024,
        "backup manifest exceeds bound"
    );
    let m: Manifest = serde_json::from_slice(&bytes)?;
    ensure!(
        ((m.format_version == 1 && m.broad.is_none() && m.commander.is_none())
            || (m.format_version == 2 && m.broad.is_some() && m.commander.is_none())
            || (m.format_version == 3 && m.broad.is_some())
            || (m.format_version == 4
                && m.broad.is_some()
                && m.commander.is_some()
                && m.source_service_connect.is_some())
            || (m.format_version == 5 && m.broad.is_some() && m.companion.is_some()))
            && ((m.format_version == 4 || m.format_version == 5)
                || m.source_service_connect.is_none())
            && (m.source_service_connect.is_none() || m.commander.is_some())
            && (m.format_version == 5 || m.companion.is_none())
            && tools::name(&m.source_database)
            && tools::name(&m.source_operator)
            && m.source_system_identifier.len() <= 20
            && !m.source_system_identifier.is_empty()
            && m.source_system_identifier
                .bytes()
                .all(|b| b.is_ascii_digit())
            && m.raw_records <= u64::from(limits.max_records),
        "unsupported or out-of-bound backup manifest"
    );
    m.roles.validate()?;
    m.limits.validate()?;
    if let Some(companion) = &m.companion {
        companion.validate(limits)?;
    }
    if let Some(broad) = &m.broad {
        broad.validate()?;
    }
    if let Some(commander) = &m.commander {
        commander.validate()?;
        ensure!(
            commander.indexed_records == m.raw_records
                && commander.indexed_records <= u64::from(limits.max_records)
                && commander.artifacts <= u64::from(limits.max_files)
                && commander.archive_bytes <= limits.max_archive_bytes,
            "commander snapshot exceeds restore bounds"
        );
    }
    roles::names(&m.roles, m.commander.as_ref().map(|c| &c.roles))?;
    if let Some(authorization) = &m.source_service_connect {
        authorization.validate_manifest(
            m.commander.as_ref().unwrap(),
            &m.roles,
            &m.source_operator,
        )?;
    }
    ensure!(
        m.database.path == "database.dump"
            && m.database.bytes > 0
            && m.database.bytes <= limits.max_dump_bytes
            && digest(&m.database.sha256)
            && m.database_bytes <= limits.max_database_bytes
            && m.archive.len() <= limits.max_files as usize
            && m.migrations.len() <= 64,
        "backup manifest exceeds explicit restore limits"
    );
    ensure!(
        m.archive.windows(2).all(|v| v[0].path < v[1].path)
            && m.archive.iter().all(|e| files::valid_path(&e.path)
                && (!e.path.starts_with("companion/") || m.companion.is_some())
                && e.bytes <= limits.max_file_bytes
                && digest(&e.sha256)),
        "invalid or duplicate archive manifest entry"
    );
    let names = fs::read_dir(root)?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect::<std::io::Result<Vec<_>>>()?;
    ensure!(
        names.len() == 3
            && names
                .iter()
                .all(|n| ["manifest.json", "database.dump", "archive"]
                    .iter()
                    .any(|v| n == v)),
        "unexpected backup bundle entry"
    );
    let (bytes, sha) = files::hash(&root.join("database.dump"), limits.max_dump_bytes)?;
    ensure!(
        bytes == m.database.bytes && sha == m.database.sha256,
        "database backup checksum mismatch"
    );
    if let Some(commander) = &m.commander {
        files::verify_archive_with_authority(&root.join("archive"), &m.archive, limits, true)?;
        let path = root.join("archive/.commander-authority");
        files::regular(&path, 4096)?;
        let marker: edda_commander::ApiAuthority = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(
            marker == commander.authority,
            "commander manifest/marker authority differs"
        );
    } else {
        files::verify_archive(&root.join("archive"), &m.archive, limits)?;
    }
    ensure!(
        companion::snapshot(
            &root.join("archive"),
            limits,
            m.commander
                .as_ref()
                .map(|snapshot| snapshot.profile.collector_id.as_str())
        )? == m.companion,
        "companion authority differs from explicit manifest"
    );
    Ok(m)
}

pub async fn restore(db: &mut PgConnection, options: &RestoreOptions) -> Result<Value> {
    options.limits.validate()?;
    edda_pg_session::ensure_idle_connection(db)
        .await
        .map_err(|_| anyhow::anyhow!("restore requires its own idle SQL connection"))?;
    ensure!(
        files::absent(&options.archive_dir)?,
        "restore raw directory already exists; never replaced"
    );
    let manifest = read_manifest(&options.bundle_dir, &options.limits)?;
    let endpoint = tools::Endpoint::read(db, &options.local).await?;
    ensure!(
        endpoint.operator == manifest.source_operator && endpoint.major == manifest.postgres_major,
        "restore requires same PostgreSQL major and an existing matching operator identity"
    );
    let mut check = metadata_scope(db).await?;
    roles::empty_target(&mut check, &endpoint).await?;
    alone(&mut check).await?;
    check.commit().await?;
    files::space_preflight(
        parent(&options.archive_dir)?,
        Some((&endpoint.data_dir, manifest.database_bytes)),
        &options.limits,
    )?;
    let temp = files::Temp::new(parent(&options.archive_dir)?)?;
    tools::versions(&endpoint, &temp.path).await?;
    let dump = temp.path.join("database.dump");
    let copied = files::copy(
        &options.bundle_dir.join("database.dump"),
        &dump,
        options.limits.max_dump_bytes,
    )?;
    ensure!(
        copied.bytes == manifest.database.bytes && copied.sha256 == manifest.database.sha256,
        "backup changed while preparing restore"
    );
    let raw = temp.path.join("archive");
    let copied = if manifest.commander.is_some() {
        files::copy_archive_with_authority(
            &options.bundle_dir.join("archive"),
            &raw,
            &options.limits,
            true,
        )?
    } else {
        files::copy_archive(&options.bundle_dir.join("archive"), &raw, &options.limits)?
    };
    ensure!(
        serde_json::to_vec(&copied)? == serde_json::to_vec(&manifest.archive)?,
        "raw backup changed while preparing restore"
    );
    ensure!(
        companion::snapshot(
            &raw,
            &options.limits,
            manifest
                .commander
                .as_ref()
                .map(|snapshot| snapshot.profile.collector_id.as_str())
        )? == manifest.companion,
        "companion authority changed while preparing restore"
    );
    let archive = if manifest.commander.is_none() || manifest.mirror["present"] == true {
        Some(ArchiveIndex::scan(
            &options.bundle_dir.join("archive"),
            options.limits.max_records as usize,
        )?)
    } else {
        None
    };
    if let Some(archive) = &archive {
        ensure!(
            archive.source_records() as u64 == manifest.raw_records,
            "restored raw record count mismatch"
        );
    }
    let lock = files::private_file(&raw.join("store.lock"))?;
    lock.try_lock()?;
    let marker = format!("edda-restore-v1:{}\n", manifest.backup_id);
    let mut marker_file = files::private_file(&raw.join(".restore-incomplete"))?;
    marker_file.write_all(marker.as_bytes())?;
    marker_file.sync_all()?;
    let list = tools::restore_list(&endpoint, &dump, &temp.path).await?;
    let mut preparation = metadata_scope(db).await?;
    let prepared = async {
        roles::empty_target(&mut preparation, &endpoint).await?;
        if let Some(commander) = &manifest.commander {
            roles::prepare_scoped(&mut preparation, &manifest.roles, Some(&commander.roles))
                .await?;
            roles::close_connect_scoped(
                &mut preparation,
                &endpoint,
                &manifest.roles,
                Some(&commander.roles),
            )
            .await?;
        } else {
            roles::prepare(&mut preparation, &manifest.roles).await?;
            roles::close_connect(&mut preparation, &endpoint, &manifest.roles).await?;
        }
        alone(&mut preparation).await?;
        Ok::<(), anyhow::Error>(())
    }
    .await;
    match prepared {
        Ok(()) => preparation.commit().await?,
        Err(error) => {
            preparation.rollback().await?;
            return Err(error);
        }
    }
    // Publish durable raw input before the SQL transaction can commit; its store
    // lock remains held and target DB CONNECT remains closed throughout.
    ensure!(
        files::absent(&options.archive_dir)?,
        "restore archive appeared during preparation"
    );
    files::sync(&raw)?;
    files::publish(&raw, &options.archive_dir)?;
    files::sync(parent(&options.archive_dir)?)?;
    let mut command = endpoint.command("pg_restore")?;
    command
        .arg("--no-password")
        .arg("--single-transaction")
        .arg("--exit-on-error")
        .arg("--dbname")
        .arg(&endpoint.database)
        .arg("--use-list")
        .arg(&list)
        .arg(&dump);
    tools::run(
        command,
        &temp.path.join("restore.out"),
        &temp.path.join("restore.err"),
        65536,
        u64::from(options.limits.tool_seconds),
    )
    .await?;
    // Database-wide TOC entries are excluded and access is closed again before
    // any operator inspection; no service enrollment/activation is performed.
    let mut postflight = metadata_scope(db).await?;
    let checked = async {
        if let Some(commander) = &manifest.commander {
            roles::close_connect_scoped(
                &mut postflight,
                &endpoint,
                &manifest.roles,
                Some(&commander.roles),
            )
            .await?;
        } else {
            roles::close_connect(&mut postflight, &endpoint, &manifest.roles).await?;
        }
        let audit = crate::verify_bound_configuration(&mut postflight, &manifest.roles).await?;
        ensure!(
            audit["reader_login"] == false,
            "restored reader unexpectedly permits direct login"
        );
        if let Some(commander) = &manifest.commander {
            roles::audit_scoped(
                &mut postflight,
                &manifest.roles,
                &endpoint,
                Some(&commander.roles),
            )
            .await?;
        } else {
            roles::audit_objects(&mut postflight, &manifest.roles, &endpoint).await?;
        }
        ensure!(
            commander_present(&mut postflight).await? == manifest.commander.is_some(),
            "restored commander profile differs from explicit manifest"
        );
        if let Some(commander) = &manifest.commander {
            let verified = commander_snapshot(
                &mut postflight,
                &options.archive_dir,
                &lock,
                &options.limits,
                Some(marker.as_bytes()),
            )
            .await?;
            ensure!(
                verified == *commander,
                "restored commander checkpoint differs from backup"
            );
            commander_role_audit(&mut postflight, commander).await?;
        }
        ensure!(
            migrations(&mut postflight).await? == manifest.migrations
                && edda_catalog::catalog_generation(&mut postflight).await?
                    == manifest.catalog_generation,
            "restored migration/catalog checkpoint mismatch"
        );
        let mirror = if let Some(archive) = &archive {
            edda_private_journal::verify_archive_mirror(&mut postflight, archive).await?
        } else {
            ensure!(
                !edda_private_journal::archive_mirror_present(&mut postflight).await?,
                "unexpected private mirror requires explicit archive verification"
            );
            json!({"present":false,"raw_authority":"filesystem_archive"})
        };
        ensure!(
            mirror == manifest.mirror,
            "restored raw mirror checkpoint differs from backup"
        );
        let broad_snapshot = edda_ingestion::broad_restore::snapshot(&mut postflight).await?;
        ensure!(
            manifest
                .broad
                .as_ref()
                .map_or(broad_snapshot.runs == 0, |expected| expected
                    == &broad_snapshot),
            "restored Broad snapshot differs from backup"
        );
        let readiness = edda_ingestion::quiesce_restored_sources(&mut postflight).await?;
        let broad_recovery = edda_ingestion::broad_restore::quiesce(&mut postflight).await?;
        if manifest.commander.is_some() {
            files::verify_marked_archive_with_authority(
                &options.archive_dir,
                &manifest.archive,
                &options.limits,
                true,
            )?;
        } else {
            files::verify_marked_archive(&options.archive_dir, &manifest.archive, &options.limits)?;
        }
        ensure!(
            companion::snapshot(
                &options.archive_dir,
                &options.limits,
                manifest
                    .commander
                    .as_ref()
                    .map(|snapshot| snapshot.profile.collector_id.as_str())
            )? == manifest.companion,
            "restored companion authority differs from backup"
        );
        Ok::<_, anyhow::Error>((readiness, broad_recovery))
    }
    .await;
    let (readiness, broad_recovery) = match checked {
        Ok(value) => {
            postflight.commit().await?;
            value
        }
        Err(error) => {
            postflight.rollback().await?;
            return Err(error);
        }
    };
    files::regular(&options.archive_dir.join(".restore-incomplete"), 128)?;
    ensure!(
        fs::read(options.archive_dir.join(".restore-incomplete"))? == marker.as_bytes(),
        "restore quarantine marker changed"
    );
    if manifest.commander.is_none() {
        fs::remove_file(options.archive_dir.join(".restore-incomplete"))?;
        files::sync(&options.archive_dir)?;
    }
    drop(lock);
    Ok(
        json!({"status":if manifest.commander.is_some(){"restored_commander_quarantined"}else{"restored_offline"},"backup_id":manifest.backup_id,"raw_records":manifest.raw_records,"catalog_generation":manifest.catalog_generation,"ownership_and_acl_preserved":manifest.source_service_connect.is_none(),"managed_object_ownership_and_acl_preserved":true,
        "service_connect_open":false,"reader_login":false,"credentials_copied":false,"automatic_enrollment":false,"activated":false,"source_readiness":readiness,"fresh_resource_host_review_required":true,
        "owner_metadata_connect_activation_required":true,"service_enrollment_requires_explicit_target_connect":true,
        "source_service_connect_excluded":manifest.source_service_connect.as_ref().map_or(0,|authorization|authorization.logins.len()),"source_service_connect_restored":false,
        "companion_directory_included":manifest.companion.is_some(),"companion_files":manifest.companion.as_ref().map_or(0,|state|state.files),"companion_bytes":manifest.companion.as_ref().map_or(0,|state|state.bytes),"market_history_files":manifest.companion.as_ref().and_then(|state|state.market_history.as_ref()).map_or(0,|history|history.files),"companion_receipts_preserved":manifest.companion.is_some(),
        "broad_recovery":broad_recovery,
        "commander_rebind_required":manifest.commander.is_some(),"quarantine_marker_retained":manifest.commander.is_some(),
        "replay_authority":"restored_filesystem_archive","collector_reupload_required":false}),
    )
}
