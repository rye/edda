//! Explicit opt-in receipt protocol. SQL has only locators/checksums and one
//! bounded intent; immutable filesystem artifacts remain the content authority.
use crate::archive::{OfflineArchive, bootstrap_locked, read_file};
use crate::repository::{lock, sha};
use crate::{ArtifactDescriptor, CommanderProfile, RecordMetadata, StoredRecord};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;
pub const AUTHORITY_MARKER: &str = ".commander-authority";
const INTENT: &str = ".commander-receipt-intent";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiAuthority {
    pub version: u32,
    pub profile_id: Uuid,
    pub authority_id: Uuid,
    pub generation_id: Uuid,
    pub filesystem: ArchiveIdentity,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveIdentity {
    pub root_device: u64,
    pub root_inode: u64,
    pub lock_device: u64,
    pub lock_inode: u64,
}
impl ArchiveIdentity {
    pub fn read(root: &Path, lock: &File) -> Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let directory = fs::symlink_metadata(root)?;
            let path_lock = fs::symlink_metadata(root.join("store.lock"))?;
            let held = lock.metadata()?;
            ensure!(
                directory.file_type().is_dir()
                    && path_lock.file_type().is_file()
                    && held.file_type().is_file()
                    && held.nlink() == 1
                    && path_lock.dev() == held.dev()
                    && path_lock.ino() == held.ino()
                    && directory.dev() == held.dev(),
                "archive physical root/held lock differs or spans volumes"
            );
            Ok(Self {
                root_device: directory.dev(),
                root_inode: directory.ino(),
                lock_device: held.dev(),
                lock_inode: held.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = (root, lock);
            anyhow::bail!("physical commander authority currently requires Unix")
        }
    }
}
impl ApiAuthority {
    pub fn verify_archive(&self, root: &Path, lock: &File) -> Result<()> {
        ensure!(
            self.filesystem == ArchiveIdentity::read(root, lock)?,
            "physical commander archive differs; explicit offline rebind required"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    token: Uuid,
    artifact: ArtifactDescriptor,
    records: Vec<RecordMetadata>,
}
impl Intent {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.token.is_nil()
                && self.artifact.kind == "batch"
                && crate::archive::valid_key("batch", &self.artifact.key)
                && (1..=8388608).contains(&self.artifact.bytes)
                && (1..=256).contains(&self.artifact.records)
                && self.records.len() == self.artifact.records as usize,
            "invalid bounded receipt intent"
        );
        ensure!(
            bounded_json(self, 270336)?.len() <= 270336,
            "receipt intent capacity reached"
        );
        Ok(())
    }
}
struct Capped {
    bytes: Vec<u8>,
    max: usize,
}
impl Write for Capped {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.max.saturating_sub(self.bytes.len()) {
            return Err(io::Error::other(
                "bounded commander document exceeds capacity",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub(crate) fn bounded_json(value: &impl Serialize, max: usize) -> Result<Vec<u8>> {
    let mut writer = Capped {
        bytes: Vec::with_capacity(max.min(16384)),
        max,
    };
    serde_json::to_writer(&mut writer, value)?;
    Ok(writer.bytes)
}
fn absent(path: &Path) -> Result<bool> {
    Ok(edda_files::entry_absent(path)?)
}
fn scratch_path(path: &Path) -> Result<PathBuf> {
    let name = path
        .file_name()
        .context("publication filename missing")?
        .to_str()
        .context("publication filename is not UTF8")?;
    Ok(path.with_file_name(format!(".{name}.pending")))
}
fn read_optional<T: serde::de::DeserializeOwned>(path: &Path, max: u64) -> Result<Option<T>> {
    if absent(path)? {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&read_file(path, max)?)?))
}
pub(crate) fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("publication parent missing")?;
    // Deterministic scratch makes interrupted writes discoverable from the
    // single pending intent. Never accumulate unaccounted random raw scratch.
    let scratch = scratch_path(path)?;
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(&scratch)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    // No replacement, copy or cleanup of uncertain raw publication.
    edda_files::publish_new(&scratch, path)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}
async fn durable(db: &mut PgConnection) -> Result<()> {
    let safe: bool=sqlx::query_scalar("SELECT pg_catalog.current_setting('fsync')='on' AND pg_catalog.current_setting('full_page_writes')='on' AND NOT pg_catalog.pg_is_in_recovery()") .fetch_one(db).await?;
    ensure!(
        safe,
        "SQL receipt authority requires durable writable PostgreSQL"
    );
    Ok(())
}
/// An additional database-session fence prevents two archive copies from
/// accepting against one SQL authority. One dedicated connection owns it;
/// do not return that connection to a shared pool or hand it to other work.
pub async fn attach_writer_session(db: &mut PgConnection) -> Result<()> {
    let owns:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_locks l WHERE l.locktype='advisory' AND l.database=(SELECT oid FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()) AND l.classid=0 AND l.objid=734781944 AND l.objsubid=1 AND l.mode='ExclusiveLock' AND l.granted AND l.pid=pg_catalog.pg_backend_pid())").fetch_one(&mut *db).await?;
    if !owns {
        let acquired: bool = sqlx::query_scalar("SELECT pg_catalog.pg_try_advisory_lock($1)")
            .bind(734781944_i64)
            .fetch_one(db)
            .await?;
        ensure!(
            acquired,
            "another database writer session owns this commander authority"
        );
    }
    Ok(())
}
async fn write_port(
    db: &mut PgConnection,
    sql: &str,
    args: &[String],
    values: &[Value],
) -> Result<Value> {
    durable(db).await?;
    let mut tx = db.begin().await?;
    let result = async {
        lock(&mut tx).await?;
        sqlx::query("SET LOCAL synchronous_commit=on")
            .execute(&mut *tx)
            .await?;
        let mut query = sqlx::query_scalar::<_, Value>(sql);
        for arg in args {
            query = query.bind(arg);
        }
        for value in values {
            query = query.bind(value);
        }
        Ok::<_, anyhow::Error>(query.fetch_one(&mut *tx).await?)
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
pub async fn receipt_status(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT edda_commander.receipt_status()")
        .fetch_one(db)
        .await?)
}
pub async fn lookup_receipts(
    db: &mut PgConnection,
    sequences: &[u64],
) -> Result<Vec<RecordMetadata>> {
    ensure!(
        !sequences.is_empty() && sequences.len() <= 256,
        "receipt lookup must contain1..256 sequences"
    );
    let value: Value = sqlx::query_scalar("SELECT edda_commander.lookup_receipts($1)")
        .bind(json!(
            sequences.iter().map(u64::to_string).collect::<Vec<_>>()
        ))
        .fetch_one(db)
        .await?;
    Ok(serde_json::from_value(value)?)
}
/// Full explicit offline validation. The private marker is published before
/// SQL binding; any failure after publication leaves legacy writes refused.
pub async fn prepare_api(
    db: &mut PgConnection,
    path: &Path,
    max_seconds: u32,
) -> Result<ApiAuthority> {
    ensure!(
        (1..=60).contains(&max_seconds),
        "finite API preparation budget required"
    );
    durable(db).await?;
    let profile = crate::read_profile(db).await?;
    let archive = OfflineArchive::open(path, &profile)?;
    ensure!(
        absent(&scratch_path(&archive.root.join(AUTHORITY_MARKER))?)?,
        "unfinished authority publication requires explicit recovery"
    );
    let status = receipt_status(db).await?;
    let prior_marker = read_optional::<ApiAuthority>(&archive.root.join(AUTHORITY_MARKER), 4096)?;
    if let Some(marker) = &prior_marker {
        marker.verify_archive(&archive.root, &archive._lock)?;
        ensure!(
            marker.version == 1
                && marker.profile_id == profile.profile_id
                && status["generation_id"] == marker.generation_id.to_string()
                && (status["authority_id"].is_null()
                    || status["authority_id"] == marker.authority_id.to_string())
                && (status["filesystem"].is_null()
                    || status["filesystem"] == serde_json::to_value(&marker.filesystem)?),
            "existing authority differs before offline preparation"
        );
    }
    let other_writer:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_locks l WHERE l.locktype='advisory' AND l.database=(SELECT oid FROM pg_catalog.pg_database WHERE datname=pg_catalog.current_database()) AND l.classid=0 AND l.objid=734781944 AND l.objsubid=1 AND l.mode='ExclusiveLock' AND l.granted AND l.pid<>pg_catalog.pg_backend_pid())").fetch_one(&mut *db).await?;
    ensure!(
        !other_writer,
        "active database writer session prevents offline preparation"
    );
    ensure!(
        status["pending"].is_null() && absent(&archive.root.join(INTENT))?,
        "pending receipt must recover before offline preparation"
    );
    bootstrap_locked(db, &archive, &profile, max_seconds, Instant::now(), false).await?;
    let context = crate::read_runtime_context(db, &profile.checkpoint)
        .await?
        .context("active compatible checkpoint required")?;
    let status = receipt_status(db).await?;
    ensure!(
        !context.transport_gap
            && context.projection.processed_through.to_string()
                == status["receipt_through"]
                    .as_str()
                    .context("missing receipt extent")?,
        "active checkpoint does not cover complete raw archive"
    );
    let generation: Uuid = status["generation_id"]
        .as_str()
        .context("active generation missing")?
        .parse()?;
    let marker = prior_marker;
    let expected = ApiAuthority {
        version: 1,
        profile_id: profile.profile_id,
        authority_id: marker
            .as_ref()
            .map_or_else(Uuid::new_v4, |m| m.authority_id),
        generation_id: generation,
        filesystem: ArchiveIdentity::read(&archive.root, &archive._lock)?,
    };
    ensure!(
        marker.as_ref().is_none_or(|m| m == &expected) && !expected.authority_id.is_nil(),
        "existing API authority marker conflicts; explicit recovery required"
    );
    if !status["authority_id"].is_null() {
        ensure!(
            status["authority_id"] == expected.authority_id.to_string(),
            "SQL/FS API authority differs"
        );
    }
    if marker.is_none() {
        publish(
            &archive.root.join(AUTHORITY_MARKER),
            &bounded_json(&expected, 4096)?,
        )?;
    }
    write_port(db,"SELECT edda_commander.bind_api_authority($1::pg_catalog.text::pg_catalog.uuid,$2::pg_catalog.text::pg_catalog.uuid,$3)", &[expected.authority_id.to_string(),generation.to_string()], &[serde_json::to_value(&expected.filesystem)?]).await?;
    Ok(expected)
}
/// One process holds the archive lock for its lifetime. Startup reads only the
/// fixed marker, enrollment and single bounded intent; it never maps history.
pub struct OnlineArchive {
    archive: OfflineArchive,
    profile: CommanderProfile,
    authority: ApiAuthority,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptStage {
    Prepared,
    IntentSynced,
    RawSynced,
    SqlCommitted,
    IntentCleared,
}
pub struct TickOutput {
    /// Verified checkpoint before this committed step, for ephemeral live-only
    /// fanout after commit. At most256records/4MiB; never a history replay map.
    pub before: crate::Projection,
    pub records: Vec<StoredRecord>,
    pub processed_through: u64,
}
impl OnlineArchive {
    pub async fn open(db: &mut PgConnection, path: &Path, expected: &ApiAuthority) -> Result<Self> {
        ensure!(
            expected.version == 1 && !expected.authority_id.is_nil(),
            "unsupported API authority marker"
        );
        durable(db).await?;
        let value: Value = sqlx::query_scalar("SELECT edda_commander.ingest_profile()")
            .fetch_one(&mut *db)
            .await?;
        let profile: CommanderProfile = serde_json::from_value(value)?;
        profile.validate()?;
        let archive = OfflineArchive::open(path, &profile)?;
        ensure!(
            absent(&scratch_path(&archive.root.join(AUTHORITY_MARKER))?)?,
            "unfinished authority publication requires explicit recovery"
        );
        let marker: ApiAuthority = read_optional(&archive.root.join(AUTHORITY_MARKER), 4096)?
            .context("explicit prepare-api marker required")?;
        ensure!(
            &marker == expected && marker.profile_id == profile.profile_id,
            "API authority marker/profile mismatch"
        );
        marker.verify_archive(&archive.root, &archive._lock)?;
        let status = receipt_status(db).await?;
        ensure!(
            status["authority_id"] == marker.authority_id.to_string()
                && status["profile_id"] == marker.profile_id.to_string()
                && status["generation_id"] == marker.generation_id.to_string(),
            "SQL/FS authority binding differs"
        );
        ensure!(
            status["filesystem"] == serde_json::to_value(&marker.filesystem)?,
            "SQL/FS physical authority differs"
        );
        let context = crate::read_runtime_context(db, &profile.checkpoint)
            .await?
            .context("compatible active checkpoint required")?;
        crate::require_supported_versions(
            context.projection.parser_version,
            crate::REDUCER_VERSION,
        )?;
        attach_writer_session(db).await?;
        Ok(Self {
            archive,
            profile,
            authority: marker,
        })
    }
    pub fn authority(&self) -> &ApiAuthority {
        &self.authority
    }
    pub fn profile(&self) -> &CommanderProfile {
        &self.profile
    }
    fn verify_local(&self) -> Result<()> {
        self.authority
            .verify_archive(&self.archive.root, &self.archive._lock)?;
        for folder in ["records", "batches"] {
            let metadata = fs::symlink_metadata(self.archive.root.join(folder))?;
            ensure!(
                metadata.file_type().is_dir(),
                "raw artifact parent must remain a regular directory"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                ensure!(
                    metadata.dev() == self.authority.filesystem.root_device
                        && metadata.permissions().mode() & 0o077 == 0,
                    "raw artifact parent must remain private on the attested volume"
                );
            }
        }
        Ok(())
    }
    /// Release both authority fences explicitly. Dropping without this call
    /// deliberately leaves the SQL session fenced until its connection ends.
    pub async fn close(self, db: &mut PgConnection) -> Result<()> {
        let released: bool = sqlx::query_scalar("SELECT pg_catalog.pg_advisory_unlock($1)")
            .bind(734781944_i64)
            .fetch_one(db)
            .await?;
        ensure!(
            released,
            "commander writer session was not owned by this connection"
        );
        Ok(())
    }
    fn intent_path(&self) -> PathBuf {
        self.archive.root.join(INTENT)
    }
    fn artifact_path(&self, intent: &Intent) -> PathBuf {
        self.archive.root.join("batches").join(&intent.artifact.key)
    }
    fn clear(&self, intent: &Intent) -> Result<()> {
        let actual: Intent =
            read_optional(&self.intent_path(), 270336)?.context("recovery intent disappeared")?;
        ensure!(
            serde_json::to_value(&actual)? == serde_json::to_value(intent)?,
            "recovery intent changed"
        );
        fs::remove_file(self.intent_path())?;
        File::open(&self.archive.root)?.sync_all()?;
        Ok(())
    }
    async fn commit(&self, db: &mut PgConnection, intent: &Intent) -> Result<Value> {
        write_port(db,"SELECT edda_commander.commit_receipt($1::pg_catalog.text::pg_catalog.uuid,$2::pg_catalog.text::pg_catalog.uuid)",&[self.authority.authority_id.to_string(),intent.token.to_string()],&[]).await
    }
    fn validate_raw(&self, intent: &Intent) -> Result<()> {
        intent.validate()?;
        let (artifact, records) = self.archive.artifact("batch", &intent.artifact.key)?;
        let metadata = records
            .iter()
            .enumerate()
            .map(|(i, r)| crate::record_metadata(r, i as u32))
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            serde_json::to_value(artifact)? == serde_json::to_value(&intent.artifact)?
                && serde_json::to_value(metadata)? == serde_json::to_value(&intent.records)?,
            "immutable pending raw artifact differs from receipt intent"
        );
        Ok(())
    }
    /// A refused/cancelled append retains its uncertainty. Recovery completes a
    /// present verified raw artifact, or aborts only a preparation with no raw.
    pub async fn recover(&self, db: &mut PgConnection) -> Result<Value> {
        self.verify_local()?;
        attach_writer_session(db).await?;
        let status = receipt_status(db).await?;
        let disk: Option<Intent> = read_optional(&self.intent_path(), 270336)?;
        let pending: Option<Intent> = serde_json::from_value(status["pending"].clone())?;
        ensure!(
            absent(&scratch_path(&self.intent_path())?)?,
            "unfinished metadata intent publication retained; explicit recovery required"
        );
        if let Some(pending) = pending {
            pending.validate()?;
            ensure!(
                disk.as_ref().is_none_or(
                    |d| serde_json::to_value(d).ok() == serde_json::to_value(&pending).ok()
                ),
                "SQL/FS recovery intents conflict"
            );
            if absent(&self.artifact_path(&pending))? {
                ensure!(
                    absent(&scratch_path(&self.artifact_path(&pending))?)?,
                    "unfinished raw artifact publication retained; explicit recovery required"
                );
                write_port(db,"SELECT pg_catalog.jsonb_build_object('aborted',true,'result',edda_commander.abort_receipt($1::pg_catalog.text::pg_catalog.uuid,$2::pg_catalog.text::pg_catalog.uuid))",&[self.authority.authority_id.to_string(),pending.token.to_string()],&[]).await?;
                if disk.is_some() {
                    self.clear(&pending)?;
                }
                return Ok(json!({"status":"aborted_unpublished","token":pending.token}));
            }
            self.validate_raw(&pending)?;
            self.commit(db, &pending).await?;
            if disk.is_some() {
                self.clear(&pending)?;
            }
            return Ok(json!({"status":"recovered_committed","token":pending.token}));
        }
        if let Some(disk) = disk {
            disk.validate()?;
            self.validate_raw(&disk)?;
            let outcome: Value = sqlx::query_scalar(
                "SELECT edda_commander.receipt_outcome($1::pg_catalog.text::pg_catalog.uuid)",
            )
            .bind(disk.token.to_string())
            .fetch_one(&mut *db)
            .await?;
            ensure!(
                outcome == serde_json::to_value(&disk)?,
                "filesystem intent has no exact committed SQL receipt; recovery refused"
            );
            self.clear(&disk)?;
            return Ok(json!({"status":"confirmed_committed","token":disk.token}));
        }
        Ok(json!({"status":"clean"}))
    }
    pub async fn append(&self, db: &mut PgConnection, records: &[StoredRecord]) -> Result<Value> {
        self.append_with_hook(db, records, |_| Ok(())).await
    }
    /// One bounded derived-state step. Receipt acknowledgement uses the exact
    /// extent, independently of this <=256-record/4MiB hash/reducer work unit.
    pub async fn tick(&self, db: &mut PgConnection) -> Result<Value> {
        let tick = self.tick_with_records(db).await?;
        Ok(
            json!({"processed":tick.records.len(),"processed_through":tick.processed_through.to_string(),"receipt":receipt_status(db).await?}),
        )
    }
    /// Read one bounded, verified page for a disposable secondary read model.
    /// Receipt beyond the active processed checkpoint is never exposed here.
    pub async fn read_processed_records(
        &self,
        db: &mut PgConnection,
        after: u64,
    ) -> Result<(u64, Vec<StoredRecord>)> {
        self.verify_local()?;
        attach_writer_session(db).await?;
        let status = receipt_status(db).await?;
        ensure!(
            status["generation_id"].as_str() == Some(&self.authority.generation_id.to_string())
                && status["profile_id"].as_str() == Some(&self.authority.profile_id.to_string())
                && status["authority_id"].as_str()
                    == Some(&self.authority.authority_id.to_string()),
            "secondary read model authority changed; restart/rebuild required"
        );
        let through: u64 = status["processed_through"]
            .as_str()
            .context("processed checkpoint missing")?
            .parse()?;
        ensure!(
            after <= through,
            "secondary index is ahead of active checkpoint"
        );
        if after == through {
            return Ok((through, Vec::new()));
        }
        let page = crate::raw_page(db, after, 256).await?;
        let rows = page.as_array().context("raw page must be an array")?;
        ensure!(rows.len() <= 256, "raw page capacity differs");
        let mut cache: Option<(ArtifactDescriptor, Vec<StoredRecord>)> = None;
        let mut records = Vec::new();
        let mut cursor = after;
        for locator in rows {
            let seq: u64 = locator["sequence"]
                .as_str()
                .context("raw sequence missing")?
                .parse()?;
            if seq > through {
                break;
            }
            let kind = locator["artifact_kind"]
                .as_str()
                .context("raw artifact kind missing")?;
            let key = locator["artifact_key"]
                .as_str()
                .context("raw artifact key missing")?;
            if cache
                .as_ref()
                .is_none_or(|(a, _)| a.kind != kind || a.key != key)
            {
                cache = Some(self.archive.artifact(kind, key)?);
            }
            let (artifact, values) = cache.as_ref().unwrap();
            ensure!(
                locator["artifact_sha256"].as_str() == Some(&artifact.sha256)
                    && locator["artifact_bytes"].as_u64() == Some(artifact.bytes)
                    && locator["artifact_records"].as_u64() == Some(u64::from(artifact.records)),
                "secondary read artifact differs"
            );
            let slot = u32::try_from(
                locator["record_index"]
                    .as_u64()
                    .context("raw slot missing")?,
            )?;
            let record = values
                .get(slot as usize)
                .context("raw slot outside artifact")?;
            let expected = serde_json::to_value(crate::record_metadata(record, slot)?)?;
            ensure!(
                expected
                    .as_object()
                    .unwrap()
                    .iter()
                    .all(|(k, v)| locator.get(k) == Some(v))
                    && cursor.checked_add(1) == Some(record.record.sequence)
                    && seq == record.record.sequence,
                "secondary read prefix/metadata differs"
            );
            cursor = seq;
            records.push(record.clone());
        }
        ensure!(
            !records.is_empty(),
            "processed prefix cannot be resolved from canonical raw records"
        );
        let recheck = receipt_status(db).await?;
        for key in [
            "authority_id",
            "profile_id",
            "generation_id",
            "processed_through",
        ] {
            ensure!(
                recheck.get(key) == status.get(key),
                "secondary read fence changed during page verification"
            );
        }
        self.verify_local()?;
        Ok((through, records))
    }
    pub async fn tick_with_records(&self, db: &mut PgConnection) -> Result<TickOutput> {
        self.verify_local()?;
        attach_writer_session(db).await?;
        crate::advance_receipt(db, 256).await?;
        let mut projection = crate::read_runtime_context(db, &self.profile.checkpoint)
            .await?
            .context("active checkpoint missing")?
            .projection;
        let previous = projection.processed_through;
        let before = projection.clone();
        let mut processed_records = Vec::new();
        let page = crate::raw_page(db, previous, 256).await?;
        let page = page.as_array().context("bounded raw page must be array")?;
        ensure!(page.len() <= 256, "raw page row capacity differs");
        let mut cache: Option<(ArtifactDescriptor, Vec<StoredRecord>)> = None;
        let mut prefix = String::new();
        for locator in page {
            let kind = locator["artifact_kind"]
                .as_str()
                .context("raw artifact kind missing")?;
            let key = locator["artifact_key"]
                .as_str()
                .context("raw artifact key missing")?;
            if cache
                .as_ref()
                .is_none_or(|(a, _)| a.kind != kind || a.key != key)
            {
                cache = Some(self.archive.artifact(kind, key)?);
            }
            let (artifact, records) = cache.as_ref().unwrap();
            ensure!(
                artifact.sha256
                    == locator["artifact_sha256"]
                        .as_str()
                        .context("artifact checksum missing")?
                    && Some(artifact.bytes) == locator["artifact_bytes"].as_u64()
                    && Some(u64::from(artifact.records)) == locator["artifact_records"].as_u64(),
                "immutable artifact checksum/count differs"
            );
            let slot = u32::try_from(
                locator["record_index"]
                    .as_u64()
                    .context("raw locator slot missing")?,
            )?;
            let record = records
                .get(slot as usize)
                .context("raw locator outside artifact")?;
            let expected = serde_json::to_value(crate::record_metadata(record, slot)?)?;
            ensure!(
                expected
                    .as_object()
                    .unwrap()
                    .iter()
                    .all(|(k, v)| locator.get(k) == Some(v))
                    && previous <= projection.processed_through
                    && projection.processed_through.checked_add(1) == Some(record.record.sequence),
                "raw locator/prefix differs"
            );
            if let Ok(parsed) = serde_json::from_str::<Value>(&record.record.raw_line) {
                projection.apply_parsed(&parsed, record);
            } else {
                projection.malformed_record();
            }
            projection.processed_through = record.record.sequence;
            processed_records.push(record.clone());
            prefix = locator["prefix_sha256"]
                .as_str()
                .context("raw prefix missing")?
                .into();
        }
        if !page.is_empty() {
            crate::save_runtime_projection(
                db,
                self.authority.generation_id,
                previous,
                &prefix,
                &projection,
                &self.profile.checkpoint,
            )
            .await?;
        }
        Ok(TickOutput {
            before,
            records: processed_records,
            processed_through: projection.processed_through,
        })
    }
    /// Hooks report durable boundaries and may stop work. A stopped operation
    /// must recover before another append; used by owned crash-window proofs.
    pub async fn append_with_hook<F>(
        &self,
        db: &mut PgConnection,
        records: &[StoredRecord],
        mut hook: F,
    ) -> Result<Value>
    where
        F: FnMut(ReceiptStage) -> Result<()>,
    {
        self.verify_local()?;
        attach_writer_session(db).await?;
        ensure!(
            !records.is_empty() && records.len() <= 256,
            "online receipt requires1..256 records"
        );
        ensure!(
            absent(&self.intent_path())? && receipt_status(db).await?["pending"].is_null(),
            "recover outstanding receipt before append"
        );
        let metadata = records
            .iter()
            .enumerate()
            .map(|(i, r)| crate::record_metadata(r, i as u32))
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            records
                .iter()
                .map(|r| r.record.raw_line.len())
                .sum::<usize>()
                <= 4194304,
            "online receipt raw bytes exceed4MiB"
        );
        let bytes = bounded_json(
            &edda_journal_archive::batch_value(records)?,
            edda_journal_archive::MAX_ARTIFACT_BYTES as usize,
        )?;
        let intent = Intent {
            token: Uuid::new_v4(),
            artifact: ArtifactDescriptor {
                kind: "batch".into(),
                key: format!("{}.json", Uuid::new_v4()),
                sha256: sha(&bytes),
                bytes: bytes.len() as u64,
                records: records.len() as u32,
            },
            records: metadata,
        };
        intent.validate()?;
        write_port(db,"SELECT edda_commander.prepare_receipt($1::pg_catalog.text::pg_catalog.uuid,$2::pg_catalog.text::pg_catalog.uuid,$3,$4)",&[self.authority.authority_id.to_string(),intent.token.to_string()],&[serde_json::to_value(&intent.artifact)?,serde_json::to_value(&intent.records)?]).await?;
        hook(ReceiptStage::Prepared)?;
        publish(&self.intent_path(), &bounded_json(&intent, 270336)?)?;
        hook(ReceiptStage::IntentSynced)?;
        publish(&self.artifact_path(&intent), &bytes)?;
        hook(ReceiptStage::RawSynced)?;
        let receipt = self.commit(db, &intent).await?;
        hook(ReceiptStage::SqlCommitted)?;
        self.clear(&intent)?;
        hook(ReceiptStage::IntentCleared)?;
        Ok(receipt)
    }
}
