//! Separate latest-file authority; never part of journal replay or SQL reduction.
use super::*;
use edda_journal_protocol::{CompanionSnapshot, MAX_BATCH_BYTES, valid_companion_name};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    pub version: u32,
    pub collector_id: String,
    pub files: u32,
    pub bytes: u64,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub market_history: Option<MarketHistory>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MarketHistory {
    pub files: u32,
    pub bytes: u64,
    pub sha256: String,
}
impl Snapshot {
    pub fn validate(&self, limits: &BackupLimits) -> Result<()> {
        ensure!(
            self.version == 1
                && (1..=128).contains(&self.collector_id.len())
                && self.files <= 64
                && u64::from(self.files)
                    + self
                        .market_history
                        .as_ref()
                        .map_or(0, |history| u64::from(history.files))
                    <= u64::from(limits.max_files)
                && self.bytes <= limits.max_archive_bytes
                && digest(&self.sha256),
            "invalid bounded companion authority summary"
        );
        if let Some(history) = &self.market_history {
            ensure!(
                history.files <= 4096
                    && history.bytes <= 256 * 1024 * 1024
                    && history.bytes <= self.bytes
                    && digest(&history.sha256),
                "invalid bounded market history summary"
            );
        }
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    snapshot: CompanionSnapshot,
    received_at_unix: u64,
    retention: String,
}
pub(super) fn valid_market_name(name: &str) -> bool {
    name.strip_suffix(".json").is_some_and(|id| {
        id.len() == 64
            && id
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}
fn stored_bytes(
    path: &Path,
    name: &str,
    collector: &str,
    limits: &BackupLimits,
    history: bool,
) -> Result<Vec<u8>> {
    let bytes = read(path, limits.max_file_bytes.min(MAX_BATCH_BYTES as u64))?;
    let stored: Stored = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid stored companion envelope"))?;
    ensure!(
        stored.snapshot.valid() && stored.snapshot.collector_id == collector,
        "invalid or misbound companion snapshot"
    );
    if history {
        ensure!(
            valid_market_name(name)
                && stored.snapshot.name == "Market.json"
                && stored.snapshot.sha256 == name[..64]
                && stored.retention == "immutable_market_snapshot",
            "invalid retained market snapshot identity"
        );
        let content: Value = serde_json::from_str(&stored.snapshot.content)
            .map_err(|_| anyhow::anyhow!("invalid retained market JSON"))?;
        ensure!(
            content
                .get("MarketID")
                .and_then(|value| value
                    .as_u64()
                    .or_else(|| value.as_str()?.parse::<u64>().ok()))
                .is_some(),
            "retained market snapshot lacks bounded market identity"
        );
    } else {
        ensure!(
            stored.snapshot.name == name && stored.retention == "latest_observed_version",
            "invalid latest companion identity"
        );
    }
    // Receipt/capture clocks are validated as u64, then retained in exact bytes.
    let _receipt = stored.received_at_unix;
    Ok(bytes)
}
fn absorb(hash: &mut Sha256, name: &str, bytes: &[u8]) {
    hash.update((name.len() as u64).to_be_bytes());
    hash.update(name.as_bytes());
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(Sha256::digest(bytes));
}
fn market_history(
    path: &Path,
    collector: &str,
    limits: &BackupLimits,
) -> Result<Option<MarketHistory>> {
    if files::absent(path)? {
        return Ok(None);
    }
    files::directory(path)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(path)? {
        ensure!(
            names.len() < 4096 && names.len() < limits.max_files as usize,
            "retained market file count exceeds bound"
        );
        let name = entry?
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("invalid retained market filename"))?;
        ensure!(
            valid_market_name(&name),
            "unexpected retained market entry or unfinished publication"
        );
        names.push(name);
    }
    names.sort();
    let mut hash = Sha256::new();
    hash.update(b"edda-backup-market-history-v1\0");
    hash.update((collector.len() as u64).to_be_bytes());
    hash.update(collector.as_bytes());
    let mut total = 0u64;
    for name in &names {
        let bytes = stored_bytes(&path.join(name), name, collector, limits, true)?;
        total = total
            .checked_add(bytes.len() as u64)
            .context("retained market byte overflow")?;
        ensure!(
            total <= 256 * 1024 * 1024 && total <= limits.max_archive_bytes,
            "retained market bytes exceed backup bounds"
        );
        absorb(&mut hash, name, &bytes);
    }
    Ok(Some(MarketHistory {
        files: names.len() as u32,
        bytes: total,
        sha256: format!("{:x}", hash.finalize()),
    }))
}
fn read(path: &Path, maximum: u64) -> Result<Vec<u8>> {
    let mut file = files::open_regular(path, maximum)?;
    let before = file.metadata()?;
    let mut bytes = Vec::new();
    (&mut file).take(maximum + 1).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    ensure!(
        bytes.len() as u64 <= maximum
            && bytes.len() as u64 == before.len()
            && after.len() == before.len()
            && after.modified().ok() == before.modified().ok(),
        "companion authority input changed during bounded read"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let entry = fs::symlink_metadata(path)?;
        ensure!(
            after.ctime() == before.ctime()
                && after.ctime_nsec() == before.ctime_nsec()
                && entry.dev() == before.dev()
                && entry.ino() == before.ino()
                && after.nlink() == 1,
            "companion authority input identity changed"
        );
    }
    Ok(bytes)
}
pub(super) fn snapshot(
    root: &Path,
    limits: &BackupLimits,
    expected_collector: Option<&str>,
) -> Result<Option<Snapshot>> {
    let path = root.join("companion");
    if files::absent(&path)? {
        return Ok(None);
    }
    files::directory(&path)?;
    let enrollment: edda_private_journal::Enrollment =
        serde_json::from_slice(&read(&root.join("enrollment.json"), 16384)?)
            .map_err(|_| anyhow::anyhow!("invalid companion archive enrollment"))?;
    ensure!(
        (1..=128).contains(&enrollment.collector_id.len())
            && (1..=128).contains(&enrollment.stream_id.len())
            && expected_collector.is_none_or(|expected| expected == enrollment.collector_id),
        "companion enrollment differs from archive profile"
    );
    let mut names = Vec::new();
    for entry in fs::read_dir(&path)? {
        let name = entry?
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("invalid companion filename"))?;
        if name == "market-history" {
            continue;
        }
        ensure!(
            names.len() < 64 && names.len() < limits.max_files as usize,
            "companion file count exceeds bound"
        );
        ensure!(
            valid_companion_name(&name),
            "unexpected companion entry or unfinished publication"
        );
        names.push(name);
    }
    names.sort();
    let mut hash = Sha256::new();
    hash.update(b"edda-backup-companion-v1\0");
    hash.update((enrollment.collector_id.len() as u64).to_be_bytes());
    hash.update(enrollment.collector_id.as_bytes());
    let mut total = 0u64;
    for name in &names {
        let bytes = stored_bytes(
            &path.join(name),
            name,
            &enrollment.collector_id,
            limits,
            false,
        )?;
        total = total
            .checked_add(bytes.len() as u64)
            .context("companion byte overflow")?;
        ensure!(
            total <= limits.max_archive_bytes,
            "companion authority exceeds archive byte bound"
        );
        absorb(&mut hash, name, &bytes);
    }
    let market_history = market_history(
        &path.join("market-history"),
        &enrollment.collector_id,
        limits,
    )?;
    hash.update([u8::from(market_history.is_some())]);
    if let Some(history) = &market_history {
        total = total
            .checked_add(history.bytes)
            .context("companion byte overflow")?;
        hash.update(history.files.to_be_bytes());
        hash.update(history.bytes.to_be_bytes());
        hash.update(history.sha256.as_bytes());
    }
    let snapshot = Snapshot {
        version: 1,
        collector_id: enrollment.collector_id,
        files: names.len() as u32,
        bytes: total,
        sha256: format!("{:x}", hash.finalize()),
        market_history,
    };
    snapshot.validate(limits)?;
    Ok(Some(snapshot))
}
