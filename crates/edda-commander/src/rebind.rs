//! Owning offline physical-authority transition. The runtime entry point adds
//! the immutable-role/ACL audit before invoking this data-only operator port.
use crate::GenerationPolicyFence;
use crate::archive::read_file;
use crate::online::{bounded_json, publish};
use crate::repository::{lock, sha};
use crate::{ApiAuthority, ArchiveIdentity, BackupSnapshot};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Row};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;
const MIGRATION: &str = include_str!("../../../migrations/0028_quarantined_commander_rebind.sql");
const INTENT: &str = ".commander-rebind-intent";
const MARKER: &str = ".commander-authority";
const QUARANTINE: &str = ".restore-incomplete";
const AUTHORITY_SCRATCH: &str = ".commander-rebind-authority.pending";
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebindLimits {
    pub max_files: u32,
    pub max_records: u32,
    pub max_archive_bytes: u64,
    pub max_seconds: u32,
}
impl RebindLimits {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=32768).contains(&self.max_files)
                && (1..=1000000).contains(&self.max_records)
                && (1..=137438953472).contains(&self.max_archive_bytes)
                && (1..=60).contains(&self.max_seconds),
            "invalid finite physical rebind limits"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebindStage {
    IntentSynced,
    Prepared,
    Applied,
    AuthoritySynced,
    Verified,
    IntentCleared,
    QuarantineCleared,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RebindIntent {
    pub version: u32,
    pub operation_id: Uuid,
    pub previous: ApiAuthority,
    pub next: ApiAuthority,
    pub restore_marker_sha256: String,
    pub prefix_sha256: String,
    pub through: String,
    pub state_sha256: String,
    pub indexed_records: u64,
    pub raw_bytes: u64,
    pub artifacts: u64,
    pub archive_bytes: u64,
    pub profile_sha256: String,
    pub roles_sha256: String,
    pub generation_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_fence: Option<GenerationPolicyFence>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebindOutcome {
    pub operation_id: Uuid,
    pub authority: ApiAuthority,
    pub source_generation: String,
    pub processed_through: String,
    pub quarantine_cleared: bool,
    pub services_activated: bool,
}
fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl RebindIntent {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && !self.operation_id.is_nil()
                && self.previous.version == 1
                && self.next.version == 1
                && self.previous.profile_id == self.next.profile_id
                && !self.next.authority_id.is_nil()
                && !self.next.generation_id.is_nil()
                && self.previous.authority_id != self.next.authority_id
                && self.previous.generation_id != self.next.generation_id
                && self.through.parse::<u64>()? == self.indexed_records
                && self.through == self.indexed_records.to_string()
                && (1..=127).contains(&self.generation_count)
                && (self.policy_fence.is_some() || self.generation_count <= 3)
                && [
                    &self.restore_marker_sha256,
                    &self.prefix_sha256,
                    &self.state_sha256,
                    &self.profile_sha256,
                    &self.roles_sha256
                ]
                .iter()
                .all(|v| digest(v)),
            "invalid bounded frozen physical rebind intent"
        );
        if let Some(fence) = &self.policy_fence {
            ensure!(
                fence.revision <= i64::MAX as u64 && digest(&fence.sha256),
                "invalid rebind generation policy fence"
            );
        }
        bounded_json(self, 16384)?;
        Ok(())
    }
    fn matches_snapshot(&self, snapshot: &BackupSnapshot, applied: bool) -> Result<()> {
        ensure!(
            snapshot.authority
                == if applied {
                    self.next.clone()
                } else {
                    self.previous.clone()
                }
                && snapshot.prefix_sha256 == self.prefix_sha256
                && snapshot.receipt_through == self.through
                && snapshot.indexed_records == self.indexed_records
                && snapshot.raw_bytes == self.raw_bytes
                && snapshot.artifacts == self.artifacts
                && snapshot.archive_bytes == self.archive_bytes
                && snapshot.generation_count == self.generation_count + u32::from(applied),
            "physical rebind full archive proof changed"
        );
        Ok(())
    }
    fn outcome(&self) -> RebindOutcome {
        RebindOutcome {
            operation_id: self.operation_id,
            authority: self.next.clone(),
            source_generation: sha(format!(
                "edda-commander-v1:{}:{}",
                self.next.profile_id, self.next.generation_id
            )),
            processed_through: self.through.clone(),
            quarantine_cleared: true,
            services_activated: false,
        }
    }
}
fn absent(path: &Path) -> Result<bool> {
    Ok(edda_files::entry_absent(path)?)
}
fn optional<T: serde::de::DeserializeOwned>(path: &Path, max: u64) -> Result<Option<T>> {
    if absent(path)? {
        Ok(None)
    } else {
        Ok(Some(serde_json::from_slice(&read_file(path, max)?)?))
    }
}
fn sync(root: &Path) -> Result<()> {
    File::open(root)?.sync_all()?;
    Ok(())
}
pub(crate) fn root_lock(path: &Path) -> Result<(PathBuf, File)> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.file_type().is_dir(),
        "quarantined rebind requires a regular archive root"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "quarantined archive root must be private"
        );
    }
    let root = fs::canonicalize(path)?;
    let lock_path = root.join("store.lock");
    let metadata = fs::symlink_metadata(&lock_path)?;
    ensure!(
        metadata.file_type().is_file() && metadata.len() == 0,
        "existing regular empty raw store lock required"
    );
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let held = options.open(lock_path)?;
    held.try_lock()
        .context("physical rebind refuses an active raw store")?;
    ArchiveIdentity::read(&root, &held)?;
    Ok((root, held))
}
fn quarantine(expected: &[u8]) -> Result<()> {
    let text = std::str::from_utf8(expected)?;
    let id = text
        .strip_prefix("edda-restore-v1:")
        .and_then(|s| s.strip_suffix('\n'))
        .context("exact restore-v1 quarantine marker required")?;
    let uuid = Uuid::parse_str(id)?;
    ensure!(
        !uuid.is_nil() && id == uuid.to_string() && expected.len() <= 128,
        "invalid exact restore quarantine marker"
    );
    Ok(())
}
fn budget(started: Instant, limits: &RebindLimits) -> Result<u32> {
    let left = u64::from(limits.max_seconds)
        .checked_sub(started.elapsed().as_secs())
        .context("physical rebind time budget exhausted")?;
    ensure!(left > 0, "physical rebind time budget exhausted");
    Ok(u32::try_from(left)?)
}
pub(crate) async fn operator(db: &mut PgConnection) -> Result<()> {
    let mut tx = db.begin().await?;
    let result=async {
        lock(&mut tx).await?;
        let allowed:bool=sqlx::query_scalar("SELECT pg_catalog.bool_and(r.rolsuper OR pg_catalog.pg_has_role(r.oid,'pg_database_owner','MEMBER')) FROM pg_catalog.pg_roles r WHERE r.rolname IN(current_user,session_user)").fetch_one(&mut *tx).await?;
        ensure!(allowed,"physical rebind requires current and session operator authority");
        let writable:bool=sqlx::query_scalar("SELECT pg_catalog.current_setting('transaction_read_only')='off'").fetch_one(&mut *tx).await?;
        ensure!(writable,"physical rebind requires a writable operator connection");
        sqlx::query("SET LOCAL synchronous_commit=on").execute(&mut *tx).await?;
        sqlx::query("SELECT edda_commander.require_durable_write()").execute(&mut *tx).await?;Ok::<_,anyhow::Error>(())
    }.await;
    match result {
        Ok(()) => {
            tx.commit().await?;
            Ok(())
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}
async fn installed(db: &mut PgConnection) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT pg_catalog.to_regclass('edda_commander.physical_rebind') IS NOT NULL",
    )
    .fetch_one(db)
    .await?)
}
pub(crate) async fn install_rebind_migration(db: &mut PgConnection) -> Result<()> {
    let mut tx = db.begin().await?;
    lock(&mut tx).await?;
    sqlx::query("SET LOCAL synchronous_commit=on")
        .execute(&mut *tx)
        .await?;
    let result = async {
        let prior: Option<String> = sqlx::query_scalar(
            "SELECT sha256 FROM edda_commander.schema_migration WHERE version=28",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let hash = sha(MIGRATION);
        if let Some(prior) = prior {
            ensure!(prior == hash, "physical rebind migration checksum differs");
        } else {
            sqlx::raw_sql(MIGRATION).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO edda_commander.schema_migration VALUES(28,$1)")
                .bind(hash)
                .execute(&mut *tx)
                .await?;
        }
        Ok::<_, anyhow::Error>(())
    }
    .await;
    match result {
        Ok(()) => {
            tx.commit().await?;
            Ok(())
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}
async fn sql_intent(db: &mut PgConnection) -> Result<Option<(RebindIntent, String)>> {
    let mut tx = db.begin().await?;
    let result = async {
        lock(&mut tx).await?;
        if !installed(&mut tx).await? {
            return Ok(None);
        }
        let row =
            sqlx::query("SELECT intent,state FROM edda_commander.physical_rebind WHERE singleton")
                .fetch_optional(&mut *tx)
                .await?;
        row.map(|r| {
            Ok((
                serde_json::from_value(r.get::<Value, _>("intent"))?,
                r.get("state"),
            ))
        })
        .transpose()
    }
    .await;
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}
async fn sql_port(db: &mut PgConnection, sql: &str, arg: Value) -> Result<Value> {
    let mut tx = db.begin().await?;
    lock(&mut tx).await?;
    sqlx::query("SET LOCAL synchronous_commit=on")
        .execute(&mut *tx)
        .await?;
    let result = sqlx::query_scalar(sql).bind(arg).fetch_one(&mut *tx).await;
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error.into())
        }
    }
}
async fn proof_fields(db: &mut PgConnection) -> Result<(String, String, String)> {
    let mut tx = db.begin().await?;
    let result=async {
        lock(&mut tx).await?;
        let row=sqlx::query("SELECT (SELECT pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(configuration::pg_catalog.text,'UTF8')),'hex') FROM edda_commander.profile WHERE singleton) AS profile,(SELECT pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(roles::pg_catalog.text,'UTF8')),'hex') FROM edda_commander.role_binding WHERE singleton) AS roles,(SELECT c.state_sha256 FROM edda_commander.checkpoint c JOIN edda_commander.progress s ON s.active_generation=c.generation_id WHERE s.singleton) AS state").fetch_one(&mut *tx).await?;
        Ok::<_,anyhow::Error>((row.get("profile"),row.get("roles"),row.get("state")))
    }.await;
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}
async fn completed_binding(db: &mut PgConnection, expected: &ApiAuthority) -> Result<()> {
    let mut tx = db.begin().await?;
    let result = async {
        lock(&mut tx).await?;
        let bound: Value = sqlx::query_scalar("SELECT edda_commander.rebind_authority()")
            .fetch_one(&mut *tx)
            .await?;
        ensure!(
            bound == serde_json::to_value(expected)?,
            "completed SQL physical authority differs"
        );
        let checksum: Option<String> = sqlx::query_scalar(
            "SELECT sha256 FROM edda_commander.schema_migration WHERE version=28",
        )
        .fetch_optional(&mut *tx)
        .await?;
        ensure!(
            checksum.as_deref() == Some(sha(MIGRATION).as_str()),
            "completed physical rebind migration differs"
        );
        Ok::<_, anyhow::Error>(())
    }
    .await;
    match result {
        Ok(()) => {
            tx.commit().await?;
            Ok(())
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}
fn replace_authority(root: &Path, intent: &RebindIntent) -> Result<()> {
    replace_authority_pair(root, &intent.previous, &intent.next, AUTHORITY_SCRATCH)
}
pub(crate) fn replace_authority_pair(
    root: &Path,
    previous: &ApiAuthority,
    next: &ApiAuthority,
    scratch_name: &str,
) -> Result<()> {
    ensure!(
        matches!(
            scratch_name,
            AUTHORITY_SCRATCH | ".commander-upgrade-authority.pending"
        ),
        "unsupported reserved authority scratch"
    );
    let path = root.join(MARKER);
    let current: ApiAuthority = serde_json::from_slice(&read_file(&path, 4096)?)?;
    ensure!(
        current == *previous || current == *next,
        "authority metadata changed outside physical rebind"
    );
    let scratch = root.join(scratch_name);
    if current == *next {
        ensure!(
            absent(&scratch)?,
            "unexpected authority publication scratch retained"
        );
        return Ok(());
    }
    let bytes = bounded_json(next, 4096)?;
    if absent(&scratch)? {
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options.open(&scratch)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    } else {
        let partial = read_file(&scratch, 4096)?;
        ensure!(
            bytes.starts_with(&partial),
            "unfinished authority metadata differs from frozen rebind"
        );
        // This is reserved metadata scratch, never a raw artifact. A process
        // interrupted during its write may leave only the known byte prefix.
        // Repair only that prefix of the already frozen prospective authority.
        let before = fs::symlink_metadata(&scratch)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options.open(&scratch)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let actual = file.metadata()?;
            ensure!(
                actual.dev() == before.dev() && actual.ino() == before.ino() && actual.nlink() == 1,
                "authority metadata scratch changed before repair"
            );
        }
        #[cfg(not(unix))]
        {
            let _ = before;
        }
        file.set_len(0)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    let current: ApiAuthority = serde_json::from_slice(&read_file(&path, 4096)?)?;
    ensure!(
        current == *previous,
        "old authority marker CAS changed during publication"
    );
    fs::rename(&scratch, &path)?;
    sync(root)?;
    Ok(())
}
async fn audit(
    db: &mut PgConnection,
    root: &Path,
    held: &File,
    limits: &RebindLimits,
    started: Instant,
    q: &[u8],
    intent: Option<&[u8]>,
) -> Result<BackupSnapshot> {
    let seconds = budget(started, limits)?;
    match intent {
        None => {
            crate::verify_backup_archive(
                db,
                root,
                held,
                limits.max_files,
                limits.max_records,
                limits.max_archive_bytes,
                seconds,
                Some(q),
            )
            .await
        }
        Some(intent) => {
            crate::backup::verify_rebind_archive(
                db,
                root,
                held,
                limits.max_files,
                limits.max_records,
                limits.max_archive_bytes,
                seconds,
                q,
                intent,
            )
            .await
        }
    }
}
/// Data-owning port; use the runtime wrapper for the required role/ACL preaudit.
pub async fn perform_physical_rebind(
    db: &mut PgConnection,
    path: &Path,
    expected: &ApiAuthority,
    expected_restore_marker: &[u8],
    limits: &RebindLimits,
) -> Result<RebindOutcome> {
    perform_physical_rebind_with_hook(db, path, expected, expected_restore_marker, limits, |_| {
        Ok(())
    })
    .await
}
#[allow(clippy::too_many_arguments)]
pub async fn perform_physical_rebind_with_hook<F>(
    db: &mut PgConnection,
    path: &Path,
    expected: &ApiAuthority,
    q: &[u8],
    limits: &RebindLimits,
    mut hook: F,
) -> Result<RebindOutcome>
where
    F: FnMut(RebindStage) -> Result<()>,
{
    edda_pg_session::ensure_idle_connection(db).await?;
    limits.validate()?;
    quarantine(q)?;
    operator(db).await?;
    let started = Instant::now();
    let (root, held) = root_lock(path)?;
    // Claim exactly one session-lock level and release exactly that level,
    // preserving any caller-owned exclusion on the same dedicated backend.
    let acquired: bool = sqlx::query_scalar("SELECT pg_catalog.pg_try_advisory_lock($1)")
        .bind(734781944_i64)
        .fetch_one(&mut *db)
        .await?;
    ensure!(
        acquired,
        "another database writer session prevents physical rebind"
    );
    let result = perform(db, &root, &held, expected, q, limits, started, &mut hook).await;
    let released = sqlx::query_scalar::<_, bool>("SELECT pg_catalog.pg_advisory_unlock($1)")
        .bind(734781944_i64)
        .fetch_one(db)
        .await;
    match result {
        Ok(value) => {
            ensure!(released?, "physical rebind session exclusion was not owned");
            Ok(value)
        }
        Err(error) => {
            let _ = released;
            Err(error)
        }
    }
}
#[allow(clippy::too_many_arguments)]
async fn perform<F>(
    db: &mut PgConnection,
    root: &Path,
    held: &File,
    expected: &ApiAuthority,
    q: &[u8],
    limits: &RebindLimits,
    started: Instant,
    hook: &mut F,
) -> Result<RebindOutcome>
where
    F: FnMut(RebindStage) -> Result<()>,
{
    let disk: Option<RebindIntent> = optional(&root.join(INTENT), 16384)?;
    let saved = sql_intent(db).await?;
    let matching = saved.as_ref().filter(|(intent, _)| {
        intent.previous == *expected && intent.restore_marker_sha256 == sha(q)
    });
    if absent(&root.join(QUARANTINE))? {
        let (intent, state) =
            matching.context("restore quarantine marker missing for physical rebind")?;
        intent.validate()?;
        ensure!(
            state == "verified" && disk.is_none(),
            "physical rebind is not durably verified"
        );
        let current: ApiAuthority = serde_json::from_slice(&read_file(&root.join(MARKER), 4096)?)?;
        ensure!(
            current == intent.next,
            "completed physical authority marker differs"
        );
        completed_binding(db, &intent.next).await?;
        intent.next.verify_archive(root, held)?;
        sync(root)?;
        return Ok(intent.outcome());
    }
    ensure!(
        read_file(&root.join(QUARANTINE), 128)? == q,
        "restore quarantine marker differs"
    );
    let intent = if let Some(disk) = disk {
        disk.validate()?;
        if let Some((saved, state)) = &saved
            && state != "verified"
        {
            ensure!(saved == &disk, "SQL/filesystem rebind intents conflict");
        }
        disk
    } else if let Some((saved, _)) = matching {
        saved.clone()
    } else {
        ensure!(
            saved.as_ref().is_none_or(|(_, state)| state == "verified"),
            "another physical rebind is pending"
        );
        let before = audit(db, root, held, limits, started, q, None).await?;
        ensure!(
            before.authority == *expected,
            "old physical authority CAS differs"
        );
        let policy = crate::generation_policy(db).await?;
        let usage = crate::generation_usage(db).await?;
        ensure!(
            usage.total_metadata == before.generation_count
                && usage.total_metadata < policy.metadata_limit
                && usage.resident_generations < policy.resident_limit,
            "physical rebind generation resident/metadata capacity is full; no mutation performed"
        );
        let policy_fence = if crate::generation_lifecycle::installed(db).await? {
            Some(policy.fence())
        } else {
            None
        };
        let (profile_sha256, roles_sha256, state_sha256) = proof_fields(db).await?;
        RebindIntent {
            version: 1,
            operation_id: Uuid::new_v4(),
            previous: expected.clone(),
            next: ApiAuthority {
                version: 1,
                profile_id: expected.profile_id,
                authority_id: Uuid::new_v4(),
                generation_id: Uuid::new_v4(),
                filesystem: ArchiveIdentity::read(root, held)?,
            },
            restore_marker_sha256: sha(q),
            prefix_sha256: before.prefix_sha256,
            through: before.receipt_through,
            state_sha256,
            indexed_records: before.indexed_records,
            raw_bytes: before.raw_bytes,
            artifacts: before.artifacts,
            archive_bytes: before.archive_bytes,
            profile_sha256,
            roles_sha256,
            generation_count: before.generation_count,
            policy_fence,
        }
    };
    intent.validate()?;
    ensure!(
        intent.previous == *expected && intent.restore_marker_sha256 == sha(q),
        "frozen physical rebind expectation differs"
    );
    intent.next.verify_archive(root, held)?;
    let bytes = bounded_json(&intent, 16384)?;
    if absent(&root.join(INTENT))? {
        publish(&root.join(INTENT), &bytes)?;
    } else {
        ensure!(
            serde_json::from_slice::<RebindIntent>(&read_file(&root.join(INTENT), 16384)?)?
                == intent,
            "filesystem rebind intent changed"
        );
    }
    hook(RebindStage::IntentSynced)?;
    budget(started, limits)?;
    install_rebind_migration(db).await?;
    let state = sql_intent(db).await?;
    let applied = state
        .as_ref()
        .is_some_and(|(saved, state)| saved == &intent && state != "prepared");
    if !applied {
        let proof = audit(
            db,
            root,
            held,
            limits,
            started,
            q,
            Some(&read_file(&root.join(INTENT), 16384)?),
        )
        .await?;
        intent.matches_snapshot(&proof, false)?;
    }
    sql_port(
        db,
        "SELECT edda_commander.rebind_prepare($1)",
        serde_json::to_value(&intent)?,
    )
    .await?;
    hook(RebindStage::Prepared)?;
    budget(started, limits)?;
    sql_port(
        db,
        "SELECT edda_commander.rebind_apply(($1->>'operation_id')::pg_catalog.uuid)",
        json!({"operation_id":intent.operation_id}),
    )
    .await?;
    hook(RebindStage::Applied)?;
    budget(started, limits)?;
    replace_authority(root, &intent)?;
    hook(RebindStage::AuthoritySynced)?;
    intent.next.verify_archive(root, held)?;
    let after = audit(
        db,
        root,
        held,
        limits,
        started,
        q,
        Some(&read_file(&root.join(INTENT), 16384)?),
    )
    .await?;
    intent.matches_snapshot(&after, true)?;
    let (profile, roles, state) = proof_fields(db).await?;
    ensure!(
        (profile, roles, state)
            == (
                intent.profile_sha256.clone(),
                intent.roles_sha256.clone(),
                intent.state_sha256.clone()
            ),
        "physical rebind checkpoint/profile changed"
    );
    sql_port(
        db,
        "SELECT edda_commander.rebind_verify(($1->>'operation_id')::pg_catalog.uuid)",
        json!({"operation_id":intent.operation_id}),
    )
    .await?;
    hook(RebindStage::Verified)?;
    ensure!(
        serde_json::from_slice::<RebindIntent>(&read_file(&root.join(INTENT), 16384)?)? == intent,
        "rebind intent changed before durable clear"
    );
    fs::remove_file(root.join(INTENT))?;
    sync(root)?;
    hook(RebindStage::IntentCleared)?;
    budget(started, limits)?;
    ensure!(
        read_file(&root.join(QUARANTINE), 128)? == q,
        "restore quarantine changed before final clear"
    );
    fs::remove_file(root.join(QUARANTINE))?;
    sync(root)?;
    hook(RebindStage::QuarantineCleared)?;
    Ok(intent.outcome())
}
