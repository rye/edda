//! Read-only, operator-owned consistency audit for an already locked raw archive.
use crate::archive::{OfflineArchive, read_file, valid_key};
use crate::repository::sha;
use crate::{
    ApiAuthority, ArtifactDescriptor, CommanderProfile, CommanderRoles, GenerationPolicy,
    RecordMetadata, decode_checkpoint, record_metadata,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::Path,
    time::{Duration, Instant},
};
const MIGRATIONS: [(i32, &str); 8] = [
    (
        23,
        include_str!("../../../migrations/0023_commander_metadata.sql"),
    ),
    (
        24,
        include_str!("../../../migrations/0024_commander_service_profile.sql"),
    ),
    (
        27,
        include_str!("../../../migrations/0027_commander_receipt_authority.sql"),
    ),
    (
        28,
        include_str!("../../../migrations/0028_quarantined_commander_rebind.sql"),
    ),
    (
        30,
        include_str!("../../../migrations/0030_commander_checkpoint_lifecycle.sql"),
    ),
    (
        31,
        include_str!("../../../migrations/0031_commander_abandoned_builds.sql"),
    ),
    (
        32,
        include_str!("../../../migrations/0032_commander_parser_upgrade.sql"),
    ),
    (
        35,
        include_str!("../../../migrations/0035_commander_expanded_parser.sql"),
    ),
];
fn valid_migrations(migrations: &[BackupMigration]) -> bool {
    (3..=MIGRATIONS.len()).contains(&migrations.len())
        && migrations
            .iter()
            .zip(&MIGRATIONS[..migrations.len()])
            .all(|(m, (v, s))| m.version == *v && m.sha256 == sha(s))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupMigration {
    pub version: i32,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupSnapshot {
    pub version: u32,
    pub authority: ApiAuthority,
    pub profile: CommanderProfile,
    pub roles: CommanderRoles,
    pub migrations: Vec<BackupMigration>,
    pub indexed_records: u64,
    pub raw_bytes: u64,
    pub artifacts: u64,
    pub archive_bytes: u64,
    pub receipt_through: String,
    pub highest_sequence: String,
    pub hashed_through: String,
    pub prefix_sha256: String,
    pub generation_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_policy: Option<GenerationPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resident_generation_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pruned_checkpoint_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aborted_generation_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority_transition_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority_transitions_sha256: Option<String>,
    pub metadata_sha256: String,
    pub extent_sha256: String,
    pub generations_sha256: String,
}
fn digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
impl BackupSnapshot {
    pub fn validate(&self) -> Result<()> {
        self.profile.validate()?;
        self.roles.validate()?;
        let lifecycle = self.migrations.iter().any(|m| m.version == 30);
        let aborts = self.migrations.iter().any(|m| m.version == 31);
        let upgrades = self.migrations.iter().any(|m| m.version == 32);
        let generations_valid = match (
            &self.generation_policy,
            self.resident_generation_count,
            self.pruned_checkpoint_count,
            self.aborted_generation_count,
        ) {
            (None, None, None, None) => {
                self.version == 1 && !lifecycle && (1..=4).contains(&self.generation_count)
            }
            (Some(policy), Some(resident), Some(pruned), aborted) => {
                policy.validate()?;
                ((self.version == 2 && !aborts && aborted.is_none())
                    || (matches!(self.version, 3 | 4) && aborts && aborted.is_some()))
                    && lifecycle
                    && (1..=policy.metadata_limit).contains(&self.generation_count)
                    && (1..=policy.resident_limit).contains(&resident)
                    && pruned <= 127
                    && aborted.unwrap_or(0) <= 127
                    && resident
                        .checked_add(pruned)
                        .and_then(|n| n.checked_add(aborted.unwrap_or(0)))
                        == Some(self.generation_count)
            }
            _ => false,
        };
        ensure!(
            generations_valid
                && match (
                    &self.authority_transition_count,
                    &self.authority_transitions_sha256
                ) {
                    (None, None) => !upgrades && self.version != 4,
                    (Some(n), Some(hash)) =>
                        upgrades && self.version == 4 && *n < self.generation_count && digest(hash),
                    _ => false,
                }
                && self.authority.version == 1
                && !self.authority.authority_id.is_nil()
                && self.authority.profile_id == self.profile.profile_id
                && !self.authority.generation_id.is_nil()
                && self.authority.filesystem.root_device == self.authority.filesystem.lock_device
                && self.authority.filesystem.root_inode > 0
                && self.authority.filesystem.lock_inode > 0
                && valid_migrations(&self.migrations)
                && self.indexed_records <= u64::from(self.profile.max_history_records)
                && self.raw_bytes <= self.profile.max_raw_bytes
                && self.artifacts <= u64::from(self.profile.max_artifacts)
                && self.archive_bytes <= self.profile.max_archive_bytes
                && self.receipt_through == self.indexed_records.to_string()
                && (self.indexed_records == 0) == (self.raw_bytes == 0)
                && (self.artifacts == 0) == (self.archive_bytes == 0)
                && (self.indexed_records == 0) == (self.artifacts == 0)
                && self.raw_bytes >= self.indexed_records
                && self.archive_bytes >= self.raw_bytes
                && self.indexed_records <= self.artifacts * 256
                && self.raw_bytes <= self.indexed_records * 1048576
                && self.archive_bytes <= self.artifacts * 8388608
                && (self.indexed_records > 0 || self.prefix_sha256 == "0".repeat(64))
                && self.receipt_through == self.highest_sequence
                && self.receipt_through == self.hashed_through
                && [
                    &self.prefix_sha256,
                    &self.metadata_sha256,
                    &self.extent_sha256,
                    &self.generations_sha256
                ]
                .iter()
                .all(|s| digest(s)),
            "invalid bounded commander backup snapshot"
        );
        Ok(())
    }
}
pub(crate) fn budget(start: Instant, seconds: u32) -> Result<()> {
    ensure!(
        start.elapsed() < Duration::from_secs(u64::from(seconds)),
        "commander archive audit time budget exhausted"
    );
    Ok(())
}
fn private_entry(path: &Path, directory: bool, max_bytes: u64) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        if directory {
            m.file_type().is_dir()
        } else {
            m.file_type().is_file() && m.len() <= max_bytes
        },
        "unexpected or oversized commander archive entry"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        ensure!(
            m.permissions().mode() & 0o077 == 0 && (directory || m.nlink() == 1),
            "commander backup requires private non-linked input"
        );
    }
    Ok(m)
}
fn number(value: &Value, key: &str) -> Result<u64> {
    value[key]
        .as_u64()
        .context("commander counter is not a bounded unsigned integer")
}
async fn row_value(db: &mut PgConnection, table: &str) -> Result<Value> {
    // `table` is selected only by this module's fixed call sites.
    Ok(sqlx::query_scalar(&format!(
        "SELECT pg_catalog.to_jsonb(t) FROM edda_commander.{table} t WHERE singleton"
    ))
    .fetch_one(db)
    .await?)
}
fn absorb(hash: &mut Sha256, value: &Value) -> Result<()> {
    hash.update(sha(serde_json::to_vec(value)?).as_bytes());
    Ok(())
}

/// The caller retains its exact store.lock descriptor and controls the outer
/// exported snapshot. This port adds the commander transaction fence and never
/// changes state, migrations, files, authority, role grants or activation.
#[allow(clippy::too_many_arguments)]
pub async fn verify_backup_archive(
    db: &mut PgConnection,
    path: &Path,
    held_lock: &File,
    max_files: u32,
    max_records: u32,
    max_archive_bytes: u64,
    max_seconds: u32,
    expected_restore_marker: Option<&[u8]>,
) -> Result<BackupSnapshot> {
    verify_mode(
        db,
        path,
        held_lock,
        max_files,
        max_records,
        max_archive_bytes,
        max_seconds,
        expected_restore_marker,
        None,
        None,
    )
    .await
}
/// Only the owning rebind protocol can inspect its exact frozen intent while
/// ordinary capture/restore audits continue to refuse unfinished work.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn verify_rebind_archive(
    db: &mut PgConnection,
    path: &Path,
    held_lock: &File,
    max_files: u32,
    max_records: u32,
    max_archive_bytes: u64,
    max_seconds: u32,
    expected_restore_marker: &[u8],
    expected_intent: &[u8],
) -> Result<BackupSnapshot> {
    ensure!(
        !expected_intent.is_empty() && expected_intent.len() <= 16384,
        "invalid rebind audit intent bound"
    );
    verify_mode(
        db,
        path,
        held_lock,
        max_files,
        max_records,
        max_archive_bytes,
        max_seconds,
        Some(expected_restore_marker),
        Some(expected_intent),
        None,
    )
    .await
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn verify_upgrade_archive(
    db: &mut PgConnection,
    path: &Path,
    held_lock: &File,
    max_files: u32,
    max_records: u32,
    max_archive_bytes: u64,
    max_seconds: u32,
    expected_intent: &[u8],
) -> Result<BackupSnapshot> {
    ensure!(
        !expected_intent.is_empty() && expected_intent.len() <= 16384,
        "invalid parser upgrade audit intent bound"
    );
    verify_mode(
        db,
        path,
        held_lock,
        max_files,
        max_records,
        max_archive_bytes,
        max_seconds,
        None,
        None,
        Some(expected_intent),
    )
    .await
}
#[allow(clippy::too_many_arguments)]
async fn verify_mode(
    db: &mut PgConnection,
    path: &Path,
    held_lock: &File,
    max_files: u32,
    max_records: u32,
    max_archive_bytes: u64,
    max_seconds: u32,
    expected_restore_marker: Option<&[u8]>,
    expected_intent: Option<&[u8]>,
    expected_upgrade: Option<&[u8]>,
) -> Result<BackupSnapshot> {
    ensure!(
        (1..=32768).contains(&max_files)
            && (1..=1000000).contains(&max_records)
            && (1..=137438953472).contains(&max_archive_bytes)
            && (1..=60).contains(&max_seconds),
        "invalid finite commander backup limits"
    );
    edda_pg_session::ensure_typed_or_idle_connection(db)
        .await
        .map_err(|_| {
            anyhow::anyhow!("commander audit requires an idle connection or SQLx-owned transaction")
        })?;
    let started = Instant::now();
    private_entry(path, true, 0)?;
    let root = fs::canonicalize(path)?;
    // Re-locking the same open file description is idempotent. A separately
    // opened descriptor cannot bypass another process's exclusive lock.
    held_lock
        .try_lock()
        .context("commander backup raw lock is not exclusively held")?;
    crate::ArchiveIdentity::read(&root, held_lock)?;
    let archive = OfflineArchive {
        root,
        _lock: held_lock.try_clone()?,
    };
    budget(started, max_seconds)?;
    let mut tx = db.begin().await?;
    let prior=sqlx::query("SELECT pg_catalog.current_setting('search_path') AS path,pg_catalog.current_setting('statement_timeout') AS statement,pg_catalog.current_setting('lock_timeout') AS lock,pg_catalog.current_setting('TimeZone') AS zone,pg_catalog.current_setting('bytea_output') AS bytea,pg_catalog.current_setting('extra_float_digits') AS digits").fetch_one(&mut *tx).await?;
    let result=async {
        sqlx::query("SET LOCAL search_path=pg_catalog,pg_temp").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL TimeZone='UTC'").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL bytea_output='hex'").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL extra_float_digits=3").execute(&mut *tx).await?;
        let remaining=Duration::from_secs(u64::from(max_seconds)).saturating_sub(started.elapsed()).as_millis();
        ensure!(remaining>0,"commander backup deadline exceeded before SQL audit");
        sqlx::query("SELECT pg_catalog.set_config('statement_timeout',$1,true),pg_catalog.set_config('lock_timeout',$2,true)")
            .bind(format!("{}ms",remaining.min(5000))).bind(format!("{}ms",remaining.min(2000))).execute(&mut *tx).await?;
        let operator:bool=sqlx::query_scalar("SELECT pg_catalog.bool_and(r.rolsuper OR pg_catalog.pg_has_role(r.oid,'pg_database_owner','MEMBER')) FROM pg_catalog.pg_roles r WHERE r.rolname IN(current_user,session_user)").fetch_one(&mut *tx).await?;
        ensure!(operator,"commander backup requires current and session operator authority");
        sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8)").execute(&mut *tx).await?;
        let other_writer:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_locks WHERE locktype='advisory' AND database=(SELECT oid FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()) AND classid=0 AND objid=734781944 AND objsubid=1 AND granted AND pid<>pg_catalog.pg_backend_pid())").fetch_one(&mut *tx).await?;
        ensure!(!other_writer,"commander backup refuses another online writer session");
        audit(&mut tx,&archive,held_lock,max_files,max_records,max_archive_bytes,max_seconds,started,expected_restore_marker,expected_intent,expected_upgrade).await
    }.await;
    match result {
        Ok(snapshot) => {
            sqlx::query("SELECT pg_catalog.set_config('search_path',$1,true),pg_catalog.set_config('statement_timeout',$2,true),pg_catalog.set_config('lock_timeout',$3,true),pg_catalog.set_config('TimeZone',$4,true),pg_catalog.set_config('bytea_output',$5,true),pg_catalog.set_config('extra_float_digits',$6,true)")
                .bind(prior.get::<String,_>("path")).bind(prior.get::<String,_>("statement")).bind(prior.get::<String,_>("lock")).bind(prior.get::<String,_>("zone")).bind(prior.get::<String,_>("bytea")).bind(prior.get::<String,_>("digits")).execute(&mut *tx).await?;
            tx.commit().await?;
            Ok(snapshot)
        }
        Err(_) => {
            tx.rollback().await?;
            // Deserializers and SQL diagnostics may embed the offending private
            // value. Never propagate those chains to operator CLI diagnostics.
            Err(anyhow::anyhow!(
                "commander archive consistency audit failed; input retained"
            ))
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn audit(
    db: &mut PgConnection,
    archive: &OfflineArchive,
    held_lock: &File,
    max_files: u32,
    max_records: u32,
    max_archive_bytes: u64,
    max_seconds: u32,
    started: Instant,
    expected_restore_marker: Option<&[u8]>,
    expected_intent: Option<&[u8]>,
    expected_upgrade: Option<&[u8]>,
) -> Result<BackupSnapshot> {
    let mut metadata = Sha256::new();
    metadata.update(b"edda-commander-backup-v1\0");
    let migrations: Vec<BackupMigration> = sqlx::query(
        "SELECT version,sha256 FROM edda_commander.schema_migration ORDER BY version LIMIT 9",
    )
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .map(|r| BackupMigration {
        version: r.get("version"),
        sha256: r.get("sha256"),
    })
    .collect();
    ensure!(
        valid_migrations(&migrations),
        "unsupported commander backup migration inventory/checksum"
    );
    let lifecycle = migrations.iter().any(|m| m.version == 30);
    let aborts = migrations.iter().any(|m| m.version == 31);
    let upgrades = migrations.iter().any(|m| m.version == 32);
    let policy_present: bool = sqlx::query_scalar(
        "SELECT pg_catalog.to_regclass('edda_commander.generation_policy') IS NOT NULL",
    )
    .fetch_one(&mut *db)
    .await?;
    ensure!(
        policy_present == lifecycle,
        "commander lifecycle schema/migration inventory differs"
    );
    let generation_policy = if lifecycle {
        let row = row_value(db, "generation_policy").await?;
        let report: Value = sqlx::query_scalar("SELECT edda_commander.generation_policy()")
            .fetch_one(&mut *db)
            .await?;
        let policy: GenerationPolicy = serde_json::from_value(report.clone())?;
        policy.validate()?;
        for key in [
            "version",
            "revision",
            "configured",
            "resident_limit",
            "metadata_limit",
        ] {
            ensure!(
                row[key] == report[key],
                "commander generation policy report differs from metadata"
            );
        }
        let hash:String=sqlx::query_scalar("SELECT pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to((pg_catalog.to_jsonb(p)-'singleton'-'updated_at')::pg_catalog.text,'UTF8')),'hex') FROM edda_commander.generation_policy p WHERE singleton").fetch_one(&mut *db).await?;
        ensure!(
            policy.sha256 == hash,
            "commander generation policy hash differs"
        );
        absorb(&mut metadata, &row)?;
        Some(policy)
    } else {
        None
    };
    let p = row_value(db, "profile").await?;
    let profile: CommanderProfile = serde_json::from_value(p["configuration"].clone())?;
    profile.validate()?;
    ensure!(
        p["id"] == profile.profile_id.to_string()
            && p["commander_id"] == profile.commander_id.as_str()
            && p["collector_id"] == profile.collector_id.as_str()
            && p["stream_id"] == profile.stream_id
            && number(&p, "max_history_records")? == u64::from(profile.max_history_records)
            && number(&p, "max_raw_bytes")? == profile.max_raw_bytes
            && number(&p, "max_archive_bytes")? == profile.max_archive_bytes
            && number(&p, "max_artifacts")? == u64::from(profile.max_artifacts)
            && p["checkpoint_bounds"] == serde_json::to_value(&profile.checkpoint)?
            && number(&p, "max_checkpoint_bytes")? == u64::from(profile.checkpoint.max_bytes),
        "commander profile columns/configuration differ"
    );
    let roles_row = row_value(db, "role_binding").await?;
    let roles: CommanderRoles = serde_json::from_value(roles_row["roles"].clone())?;
    roles.validate()?;
    ensure!(
        roles_row["version"] == 1 && roles_row["profile_id"] == profile.profile_id.to_string(),
        "commander role binding differs from profile"
    );
    let authority: ApiAuthority = serde_json::from_slice(&read_file(
        &archive.root.join(".commander-authority"),
        4096,
    )?)?;
    let a = row_value(db, "api_authority").await?;
    ensure!(
        authority.version == 1
            && authority.profile_id == profile.profile_id
            && a["authority_id"] == authority.authority_id.to_string()
            && a["profile_id"] == authority.profile_id.to_string()
            && a["generation_id"] == authority.generation_id.to_string()
            && a["filesystem"] == serde_json::to_value(&authority.filesystem)?,
        "commander SQL/marker authority differs"
    );
    let marker = archive.root.join(".restore-incomplete");
    if let Some(expected) = expected_restore_marker {
        ensure!(
            !expected.is_empty() && expected.len() <= 4096 && read_file(&marker, 4096)? == expected,
            "restore quarantine marker differs"
        );
    } else {
        ensure!(
            edda_files::entry_absent(&marker)?,
            "commander source is quarantined"
        );
        authority.verify_archive(&archive.root, held_lock)?;
    }
    let enrollment: Value =
        serde_json::from_slice(&read_file(&archive.root.join("enrollment.json"), 16384)?)?;
    ensure!(
        enrollment.as_object().is_some_and(|v| v.len() == 2)
            && enrollment["collector_id"] == profile.collector_id.as_str()
            && enrollment["stream_id"] == profile.stream_id,
        "commander archive enrollment differs"
    );
    let pending: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_commander.pending_receipt)")
            .fetch_one(&mut *db)
            .await?;
    ensure!(!pending, "commander backup refuses pending receipts");
    let progress = row_value(db, "progress").await?;
    ensure!(
        progress["profile_id"] == profile.profile_id.to_string()
            && progress["active_generation"] == authority.generation_id.to_string()
            && progress["bootstrap_complete"] == true,
        "commander backup requires complete prepared authority"
    );
    let indexed = number(&progress, "indexed_records")?;
    let raw_bytes = number(&progress, "indexed_raw_bytes")?;
    let artifacts = number(&progress, "artifacts")?;
    let archive_bytes = number(&progress, "artifact_bytes")?;
    let through = number(&progress, "receipt_through")?;
    ensure!(
        indexed <= u64::from(max_records)
            && artifacts <= u64::from(max_files)
            && archive_bytes <= max_archive_bytes
            && indexed <= u64::from(profile.max_history_records)
            && raw_bytes <= profile.max_raw_bytes
            && artifacts <= u64::from(profile.max_artifacts)
            && archive_bytes <= profile.max_archive_bytes
            && through == indexed
            && number(&progress, "received_through")? == through
            && number(&progress, "highest_sequence")? == through,
        "commander backup requires bounded, caught-up contiguous receipt/hash history"
    );
    for value in [&p, &roles_row, &a, &progress] {
        absorb(&mut metadata, value)?;
    }
    let rebind_table: bool = sqlx::query_scalar(
        "SELECT pg_catalog.to_regclass('edda_commander.physical_rebind') IS NOT NULL",
    )
    .fetch_one(&mut *db)
    .await?;
    ensure!(
        rebind_table == migrations.iter().any(|migration| migration.version == 28),
        "commander rebind table/migration inventory differs"
    );
    let fs_intent = archive.root.join(".commander-rebind-intent");
    let mut permitted_tip: Option<ApiAuthority> = None;
    if let Some(expected) = expected_intent {
        ensure!(
            expected_restore_marker.is_some()
                && rebind_table
                && read_file(&fs_intent, 16384)? == expected,
            "rebind filesystem intent differs"
        );
    } else {
        ensure!(
            edda_files::entry_absent(&fs_intent)?,
            "commander backup refuses a rebind filesystem intent"
        );
    }
    if rebind_table {
        let rebind: Option<Value> = sqlx::query_scalar(
            "SELECT pg_catalog.to_jsonb(r) FROM edda_commander.physical_rebind r WHERE singleton",
        )
        .fetch_optional(&mut *db)
        .await?;
        if let Some(row) = &rebind {
            let state = row["state"].as_str().context("rebind state missing")?;
            if state == "verified" && !upgrades {
                let next: ApiAuthority = serde_json::from_value(row["intent"]["next"].clone())?;
                ensure!(
                    next == authority,
                    "completed rebind authority differs from current marker"
                );
            } else if state != "verified" {
                let expected: Value = serde_json::from_slice(
                    expected_intent.context("commander backup refuses unfinished SQL rebind")?,
                )?;
                ensure!(
                    matches!(state, "prepared" | "applied") && row["intent"] == expected,
                    "rebind SQL intent differs"
                );
                let previous: ApiAuthority = serde_json::from_value(expected["previous"].clone())?;
                let next: ApiAuthority = serde_json::from_value(expected["next"].clone())?;
                ensure!(
                    authority
                        == if state == "prepared" {
                            previous.clone()
                        } else {
                            next
                        },
                    "rebind phase/current authority differs"
                );
                permitted_tip = Some(previous);
            }
        }
        absorb(&mut metadata, &rebind.unwrap_or(Value::Null))?;
    }
    let upgrade_table: bool = sqlx::query_scalar(
        "SELECT pg_catalog.to_regclass('edda_commander.parser_upgrade') IS NOT NULL",
    )
    .fetch_one(&mut *db)
    .await?;
    ensure!(
        upgrade_table == upgrades,
        "parser upgrade schema/migration inventory differs"
    );
    let upgrade_file = archive.root.join(".commander-upgrade-intent");
    if let Some(expected) = expected_upgrade {
        ensure!(
            upgrades
                && expected_restore_marker.is_none()
                && expected_intent.is_none()
                && read_file(&upgrade_file, 16384)? == expected,
            "parser upgrade filesystem intent differs"
        );
        let expected: Value = serde_json::from_slice(expected)?;
        let valid: bool = sqlx::query_scalar("SELECT edda_commander.valid_upgrade_intent($1)")
            .bind(&expected)
            .fetch_one(&mut *db)
            .await?;
        ensure!(valid, "invalid frozen parser upgrade audit intent");
    } else {
        ensure!(
            edda_files::entry_absent(&upgrade_file)?,
            "commander backup refuses parser upgrade filesystem intent"
        );
    }
    if upgrades {
        let upgrade: Option<Value> = sqlx::query_scalar(
            "SELECT pg_catalog.to_jsonb(u) FROM edda_commander.parser_upgrade u WHERE singleton",
        )
        .fetch_optional(&mut *db)
        .await?;
        if let Some(row) = &upgrade {
            let state = row["state"]
                .as_str()
                .context("parser upgrade state missing")?;
            if state != "verified" {
                let expected: Value = serde_json::from_slice(
                    expected_upgrade
                        .context("commander backup refuses unfinished SQL parser upgrade")?,
                )?;
                ensure!(
                    matches!(state, "prepared" | "applied") && row["intent"] == expected,
                    "parser upgrade SQL intent differs"
                );
                let previous: ApiAuthority = serde_json::from_value(expected["previous"].clone())?;
                let next: ApiAuthority = serde_json::from_value(expected["next"].clone())?;
                ensure!(
                    authority
                        == if state == "prepared" {
                            previous.clone()
                        } else {
                            next
                        },
                    "parser upgrade phase/authority differs"
                );
                permitted_tip = Some(previous);
            }
        }
        absorb(&mut metadata, &upgrade.unwrap_or(Value::Null))?;
    }
    let authority_history = if upgrades {
        Some(
            crate::authority_history::audit(
                db,
                &authority,
                generation_policy
                    .as_ref()
                    .context("parser upgrade requires lifecycle policy")?,
                permitted_tip.as_ref(),
                started,
                max_seconds,
            )
            .await?,
        )
    } else {
        None
    };
    if let Some((count, hash)) = &authority_history {
        absorb(
            &mut metadata,
            &json!({"authority_transition_count":count,"authority_transitions_sha256":hash}),
        )?;
    }
    let mut files = 0u64;
    let mut file_bytes = 0u64;
    let mut fs_artifacts = 0u64;
    for entry in fs::read_dir(&archive.root)? {
        budget(started, max_seconds)?;
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("invalid commander archive entry name"))?;
        // Companion latest-file state is a separate authority. Its private
        // namespace is preserved but not interpreted/counted as journal facts.
        // The runtime bundle verifies its own bounded snapshot separately.
        if name == "records" || name == "batches" || name == "companion" {
            let parent = private_entry(&entry.path(), true, 0)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                ensure!(
                    parent.dev() == fs::symlink_metadata(&archive.root)?.dev(),
                    "commander raw parents span unmeasured filesystems"
                );
            }
            #[cfg(not(unix))]
            {
                let _ = parent;
            }
            continue;
        }
        ensure!(
            [
                "store.lock",
                "enrollment.json",
                "processing.jsonl",
                ".commander-authority"
            ]
            .contains(&name.as_str())
                || (name == ".restore-incomplete" && expected_restore_marker.is_some())
                || (name == ".commander-rebind-intent" && expected_intent.is_some())
                || (name == ".commander-upgrade-intent" && expected_upgrade.is_some()),
            "unexpected commander archive file or unfinished receipt scratch"
        );
        let m = private_entry(&entry.path(), false, max_archive_bytes)?;
        files += 1;
        file_bytes = file_bytes
            .checked_add(m.len())
            .context("commander archive size overflow")?;
    }
    for (folder, kind) in [("records", "legacy"), ("batches", "batch")] {
        let parent = archive.root.join(folder);
        private_entry(&parent, true, 0)?;
        for entry in fs::read_dir(parent)? {
            budget(started, max_seconds)?;
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("invalid commander artifact name"))?;
            ensure!(
                valid_key(kind, &name),
                "unexpected commander artifact or unfinished scratch"
            );
            let m = private_entry(&entry.path(), false, 8388608)?;
            files += 1;
            fs_artifacts += 1;
            file_bytes = file_bytes
                .checked_add(m.len())
                .context("commander archive size overflow")?;
            ensure!(
                files <= u64::from(max_files) && file_bytes <= max_archive_bytes,
                "commander filesystem inventory exceeds backup limits"
            );
        }
    }
    ensure!(
        files <= u64::from(max_files)
            && file_bytes <= max_archive_bytes
            && fs_artifacts == artifacts,
        "commander artifact/filesystem inventory differs"
    );
    let mut last_kind = String::new();
    let mut last_key = String::new();
    let mut seen_artifacts = 0u64;
    let mut seen_bytes = 0u64;
    let mut visits = 0u64;
    let mut canonical_records = 0u64;
    let mut canonical_bytes = 0u64;
    loop {
        budget(started, max_seconds)?;
        let row=sqlx::query("SELECT kind,key,sha256,bytes,records,pg_catalog.to_jsonb(a) AS body FROM edda_commander.artifact a WHERE (kind,key)>($1,$2) ORDER BY kind,key LIMIT 1").bind(&last_kind).bind(&last_key).fetch_optional(&mut *db).await?;
        let Some(row) = row else { break };
        last_kind = row.get("kind");
        last_key = row.get("key");
        let declared = ArtifactDescriptor {
            kind: last_kind.clone(),
            key: last_key.clone(),
            sha256: row.get("sha256"),
            bytes: u64::try_from(row.get::<i64, _>("bytes"))?,
            records: u32::try_from(row.get::<i32, _>("records"))?,
        };
        let (actual, records) = archive.artifact(&last_kind, &last_key)?;
        ensure!(
            serde_json::to_value(&declared)? == serde_json::to_value(&actual)?,
            "commander artifact checksum/count differs from SQL"
        );
        seen_artifacts += 1;
        seen_bytes = seen_bytes
            .checked_add(actual.bytes)
            .context("artifact byte overflow")?;
        visits += records.len() as u64;
        ensure!(
            seen_artifacts <= artifacts
                && seen_bytes <= archive_bytes
                && visits <= u64::from(max_records),
            "commander artifact traversal capacity exceeded"
        );
        absorb(&mut metadata, &row.get::<Value, _>("body"))?;
        let sequences: Vec<String> = records
            .iter()
            .map(|r| r.record.sequence.to_string())
            .collect();
        let rows=sqlx::query("SELECT source_sequence::pg_catalog.text AS sequence,event_id,pg_catalog.encode(file_id,'hex') AS file_id_hex,byte_offset::pg_catalog.text,received_at_unix::pg_catalog.text,raw_bytes,record_sha256,record_index,artifact_kind,artifact_key FROM edda_commander.raw_index WHERE source_sequence IN(SELECT n::pg_catalog.numeric FROM pg_catalog.unnest($1::pg_catalog.text[]) n)").bind(&sequences).fetch_all(&mut *db).await?;
        let mut index = BTreeMap::new();
        for row in rows {
            let meta = RecordMetadata {
                sequence: row.get("sequence"),
                event_id: row.get("event_id"),
                file_id_hex: row.get("file_id_hex"),
                byte_offset: row.get("byte_offset"),
                received_at_unix: row.get("received_at_unix"),
                raw_bytes: u32::try_from(row.get::<i32, _>("raw_bytes"))?,
                record_sha256: row.get("record_sha256"),
                record_index: u32::try_from(row.get::<i32, _>("record_index"))?,
            };
            index.insert(
                meta.sequence.clone(),
                (
                    meta,
                    row.get::<String, _>("artifact_kind"),
                    row.get::<String, _>("artifact_key"),
                ),
            );
        }
        for (slot, record) in records.iter().enumerate() {
            let expected = record_metadata(record, u32::try_from(slot)?)?;
            let (stored, kind, key) = index
                .get(&expected.sequence)
                .context("raw artifact has no SQL receipt metadata")?;
            let mut expected_value = serde_json::to_value(&expected)?;
            let mut stored_value = serde_json::to_value(stored)?;
            expected_value
                .as_object_mut()
                .unwrap()
                .remove("record_index");
            stored_value.as_object_mut().unwrap().remove("record_index");
            ensure!(
                expected_value == stored_value,
                "raw record differs from SQL receipt metadata"
            );
            if kind == &last_kind && key == &last_key && stored.record_index == slot as u32 {
                canonical_records += 1;
                canonical_bytes += record.record.raw_line.len() as u64;
            }
        }
    }
    ensure!(
        seen_artifacts == artifacts
            && seen_bytes == archive_bytes
            && canonical_records == indexed
            && canonical_bytes == raw_bytes,
        "commander SQL/artifact canonical inventory differs"
    );
    // A second bounded metadata-only traversal verifies every canonical locator
    // was seen, all hashes are contiguous, and every persisted prefix is exact.
    let mut after = 0u64;
    let mut prefix = "0".repeat(64);
    let mut checked = 0u64;
    loop {
        budget(started, max_seconds)?;
        let rows=sqlx::query("SELECT source_sequence::pg_catalog.text AS sequence,record_sha256,prefix_sha256,pg_catalog.to_jsonb(r) AS body FROM edda_commander.raw_index r WHERE source_sequence>$1::pg_catalog.text::pg_catalog.numeric ORDER BY source_sequence LIMIT 256").bind(after.to_string()).fetch_all(&mut *db).await?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            let n: u64 = row.get::<String, _>("sequence").parse()?;
            ensure!(
                after.checked_add(1) == Some(n),
                "commander receipt has an unprocessed gap"
            );
            prefix = sha(format!(
                "{prefix}:{n}:{}",
                row.get::<String, _>("record_sha256")
            ));
            ensure!(
                row.get::<Option<String>, _>("prefix_sha256").as_deref() == Some(prefix.as_str()),
                "commander raw prefix hash differs"
            );
            absorb(&mut metadata, &row.get::<Value, _>("body"))?;
            after = n;
            checked += 1;
            ensure!(
                checked <= indexed,
                "commander index contains unexpected records"
            );
        }
    }
    ensure!(
        checked == indexed && after == through && progress["prefix_sha256"] == prefix,
        "commander progress differs from exact raw prefix"
    );
    let extents=sqlx::query("SELECT first_sequence::pg_catalog.text AS first,last_sequence::pg_catalog.text AS last FROM edda_commander.receipt_extent ORDER BY first_sequence LIMIT 2").fetch_all(&mut *db).await?;
    ensure!(
        if through == 0 {
            extents.is_empty()
        } else {
            extents.len() == 1
                && extents[0].get::<String, _>("first") == "1"
                && extents[0].get::<String, _>("last") == through.to_string()
        },
        "commander exact receipt extents differ"
    );
    let extent_sha256 = sha(serde_json::to_vec(&if through == 0 {
        json!([])
    } else {
        json!([["1", through.to_string()]])
    })?);
    let (
        generation_count,
        resident_generation_count,
        pruned_checkpoint_count,
        aborted_generation_count,
        generations_sha256,
    ) = generations(
        db,
        &profile,
        &authority,
        through,
        &prefix,
        started,
        max_seconds,
        generation_policy.as_ref(),
        aborts,
        upgrades,
    )
    .await?;
    let snapshot = BackupSnapshot {
        version: if upgrades {
            4
        } else if aborts {
            3
        } else if lifecycle {
            2
        } else {
            1
        },
        authority,
        profile,
        roles,
        migrations,
        indexed_records: indexed,
        raw_bytes,
        artifacts,
        archive_bytes,
        receipt_through: through.to_string(),
        highest_sequence: through.to_string(),
        hashed_through: through.to_string(),
        prefix_sha256: prefix,
        generation_count,
        generation_policy,
        resident_generation_count: lifecycle.then_some(resident_generation_count),
        pruned_checkpoint_count: lifecycle.then_some(pruned_checkpoint_count),
        aborted_generation_count: aborts.then_some(aborted_generation_count),
        authority_transition_count: authority_history.as_ref().map(|(n, _)| *n),
        authority_transitions_sha256: authority_history.map(|(_, hash)| hash),
        metadata_sha256: format!("{:x}", metadata.finalize()),
        extent_sha256,
        generations_sha256,
    };
    budget(started, max_seconds)?;
    snapshot.validate()?;
    Ok(snapshot)
}

#[allow(clippy::too_many_arguments)]
async fn generations(
    db: &mut PgConnection,
    profile: &CommanderProfile,
    authority: &ApiAuthority,
    through: u64,
    prefix: &str,
    started: Instant,
    max_seconds: u32,
    policy: Option<&GenerationPolicy>,
    aborts: bool,
    upgrades: bool,
) -> Result<(u32, u32, u32, u32, String)> {
    // Only these fixed internal expressions vary with the compiled schema.
    let payload = if policy.is_some() {
        "c.payload_state"
    } else {
        "CASE WHEN c.generation_id IS NOT NULL THEN 'resident'::pg_catalog.text END"
    };
    let metadata_limit = policy.map_or(4, |p| p.metadata_limit);
    let resident_limit = policy.map_or(4, |p| p.resident_limit);
    let declared_length = if policy.is_some() {
        "c.state_bytes_length"
    } else {
        "pg_catalog.octet_length(c.state_bytes)"
    };
    // Validate cardinality and byte lengths before fetching any state payload or
    // serializing a checkpoint row. Empty building generations reserve a slot.
    let states = if aborts {
        "'active','building','retired','aborted'"
    } else {
        "'active','building','retired'"
    };
    let payloads = if aborts {
        "'resident','pruned','aborted'"
    } else {
        "'resident','pruned'"
    };
    let empty_states = if aborts {
        "'building','aborted'"
    } else {
        "'building'"
    };
    let summary=sqlx::query(&format!("SELECT pg_catalog.count(*) AS total,pg_catalog.count(*) FILTER(WHERE g.state IN('active','building') OR ({payload})='resident') AS resident,pg_catalog.count(*) FILTER(WHERE ({payload})='pruned') AS pruned,pg_catalog.count(*) FILTER(WHERE g.state='aborted') AS aborted,pg_catalog.count(*) FILTER(WHERE c.state_bytes IS NOT NULL) AS blobs,pg_catalog.count(*) FILTER(WHERE g.state NOT IN({states}) OR (c.generation_id IS NULL AND g.state NOT IN({empty_states})) OR (c.generation_id IS NOT NULL AND (({payload}) IS NULL OR ({payload}) NOT IN({payloads}) OR ({declared_length}) IS NULL OR ({declared_length}) NOT BETWEEN 2 AND $1 OR (({payload})='resident' AND (g.state='aborted' OR c.state_bytes IS NULL OR pg_catalog.octet_length(c.state_bytes) IS DISTINCT FROM ({declared_length}))) OR (({payload})='pruned' AND (g.state<>'retired' OR c.state_bytes IS NOT NULL)) OR (({payload})='aborted' AND (g.state<>'aborted' OR c.state_bytes IS NOT NULL)) OR (g.state='aborted' AND ({payload})<>'aborted')))) AS invalid FROM edda_commander.generation g LEFT JOIN edda_commander.checkpoint c ON c.generation_id=g.id")).bind(i32::try_from(profile.checkpoint.max_bytes)?).fetch_one(&mut *db).await?;
    let total = u32::try_from(summary.get::<i64, _>("total"))?;
    let resident = u32::try_from(summary.get::<i64, _>("resident"))?;
    let pruned = u32::try_from(summary.get::<i64, _>("pruned"))?;
    let aborted = u32::try_from(summary.get::<i64, _>("aborted"))?;
    ensure!(
        (1..=metadata_limit).contains(&total)
            && (1..=resident_limit).contains(&resident)
            && resident
                .checked_add(pruned)
                .and_then(|n| n.checked_add(aborted))
                == Some(total)
            && (aborts || aborted == 0)
            && summary.get::<i64, _>("blobs") <= 4
            && summary.get::<i64, _>("invalid") == 0,
        "commander generation/payload inventory exceeds bounded policy"
    );
    let rows=sqlx::query(&format!("SELECT g.id::pg_catalog.text,g.parser_version,g.reducer_version,g.state,pg_catalog.to_jsonb(g) AS generation,c.generation_id IS NOT NULL AS checkpoint_present,({payload}) AS payload_state,c.state_sha256,c.processed_through::pg_catalog.text,c.prefix_sha256,c.confirmed_position,c.observed_at,c.received_at_unix::pg_catalog.text,CASE WHEN c.generation_id IS NOT NULL AND (c.state_bytes IS NULL OR pg_catalog.octet_length(c.state_bytes)<=$1) THEN pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(pg_catalog.to_jsonb(c)::pg_catalog.text,'UTF8')),'hex') END AS checkpoint_hash FROM edda_commander.generation g LEFT JOIN edda_commander.checkpoint c ON c.generation_id=g.id ORDER BY g.id LIMIT 129")).bind(i32::try_from(profile.checkpoint.max_bytes)?).fetch_all(&mut *db).await?;
    ensure!(
        rows.len() == total as usize && rows.len() <= metadata_limit as usize,
        "commander generation history differs from bounded inventory"
    );
    let mut hash = Sha256::new();
    hash.update(if aborts {
        &b"edda-commander-generations-v3\0"[..]
    } else if policy.is_some() {
        &b"edda-commander-generations-v2\0"[..]
    } else {
        &b"edda-commander-generations-v1\0"[..]
    });
    let mut active = 0u32;
    let mut checkpoints = 0u32;
    let mut payloads = 0u32;
    for row in &rows {
        budget(started, max_seconds)?;
        absorb(&mut hash, &row.get::<Value, _>("generation"))?;
        let state: String = row.get("state");
        if state == "aborted" {
            let referenced:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_commander.physical_rebind r WHERE r.intent->'previous'->>'generation_id'=$1 OR r.intent->'next'->>'generation_id'=$1) OR EXISTS(SELECT 1 FROM edda_commander.progress WHERE active_generation=$1::pg_catalog.uuid) OR EXISTS(SELECT 1 FROM edda_commander.api_authority WHERE generation_id=$1::pg_catalog.uuid)").bind(row.get::<String,_>("id")).fetch_one(&mut *db).await?;
            ensure!(
                aborts && !referenced,
                "aborted generation is unsupported or protected"
            );
        }
        if !row.get::<bool, _>("checkpoint_present") {
            ensure!(
                state == "building" || (aborts && state == "aborted"),
                "commander generation lacks a checkpoint"
            );
            continue;
        }
        let n: u64 = row.get::<String, _>("processed_through").parse()?;
        let state_hash: String = row.get("state_sha256");
        ensure!(
            n <= through && digest(&state_hash),
            "invalid generation checkpoint prefix/hash"
        );
        let expected = if n == 0 {
            "0".repeat(64)
        } else {
            sqlx::query_scalar("SELECT prefix_sha256 FROM edda_commander.raw_index WHERE source_sequence=$1::pg_catalog.text::pg_catalog.numeric").bind(n.to_string()).fetch_one(&mut *db).await?
        };
        ensure!(
            row.get::<String, _>("prefix_sha256") == expected,
            "generation raw prefix differs"
        );
        let checkpoint_hash: String = row.get("checkpoint_hash");
        ensure!(
            digest(&checkpoint_hash),
            "invalid bounded checkpoint metadata hash"
        );
        hash.update(checkpoint_hash.as_bytes());
        checkpoints += 1;
        let position: Option<Vec<f64>> = row.get("confirmed_position");
        let observed: Option<String> = row.get("observed_at");
        let received: Option<String> = row.get("received_at_unix");
        ensure!(
            position
                .as_ref()
                .is_none_or(|p| p.len() == 3 && p.iter().all(|v| v.is_finite() && v.abs() <= 1e9))
                && observed
                    .as_ref()
                    .is_none_or(|s| s.len() <= 64 && !s.chars().any(char::is_control))
                && received
                    .as_ref()
                    .is_none_or(|s| s.parse::<u64>().ok().is_some_and(|n| s == &n.to_string()))
                && position.is_some() == received.is_some()
                && (position.is_some() || observed.is_none()),
            "invalid generation checkpoint typed metadata"
        );
        if row.get::<String, _>("payload_state") == "aborted" {
            ensure!(
                aborts && state == "aborted",
                "aborted checkpoint differs from terminal generation"
            );
            continue;
        }
        if row.get::<String, _>("payload_state") == "pruned" {
            ensure!(
                policy.is_some() && state == "retired",
                "only retired derived payloads may be pruned"
            );
            let referenced:bool=sqlx::query_scalar(if upgrades {"SELECT edda_commander.generation_operational_reference($1::pg_catalog.text::pg_catalog.uuid)"}else{"SELECT EXISTS(SELECT 1 FROM edda_commander.physical_rebind r WHERE r.intent->'previous'->>'generation_id'=$1 OR r.intent->'next'->>'generation_id'=$1)"}).bind(row.get::<String,_>("id")).fetch_one(&mut *db).await?;
            ensure!(
                !referenced,
                "physical rebind proof references a pruned checkpoint"
            );
            continue;
        }
        payloads += 1;
        ensure!(payloads <= 4, "too many resident checkpoint payloads");
        let id: String = row.get("id");
        let bytes:Option<Vec<u8>>=sqlx::query_scalar("SELECT CASE WHEN pg_catalog.octet_length(state_bytes) BETWEEN 2 AND $2 THEN state_bytes END FROM edda_commander.checkpoint WHERE generation_id=$1::pg_catalog.text::pg_catalog.uuid").bind(&id).bind(i32::try_from(profile.checkpoint.max_bytes)?).fetch_one(&mut *db).await?;
        let projection = decode_checkpoint(
            &bytes.context("resident checkpoint exceeds finite byte limit")?,
            &state_hash,
            &profile.checkpoint,
        )?;
        ensure!(
            projection.processed_through == n
                && projection.parser_version == u32::try_from(row.get::<i32, _>("parser_version"))?,
            "commander checkpoint/parser prefix differs"
        );
        let location = projection.confirmed_location.as_ref();
        ensure!(
            position == location.map(|l| l.star_pos_ly.to_vec())
                && observed == location.and_then(|l| l.observed_at.clone())
                && received == location.map(|l| l.received_at_unix.to_string()),
            "checkpoint typed interest differs from normalized state"
        );
        if state == "active" {
            active += 1;
            crate::require_supported_versions(
                u32::try_from(row.get::<i32, _>("parser_version"))?,
                u32::try_from(row.get::<i32, _>("reducer_version"))?,
            )?;
            ensure!(
                id == authority.generation_id.to_string() && n == through && expected == prefix,
                "active commander checkpoint is not caught up"
            );
        }
    }
    let count: i64 =
        sqlx::query_scalar("SELECT pg_catalog.count(*) FROM edda_commander.checkpoint")
            .fetch_one(db)
            .await?;
    ensure!(
        active == 1 && count == i64::from(checkpoints),
        "commander checkpoint/generation inventory differs"
    );
    Ok((
        total,
        resident,
        pruned,
        aborted,
        format!("{:x}", hash.finalize()),
    ))
}
