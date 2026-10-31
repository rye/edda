//! Versioned redacted disposition format. No provider parser or SQL dependency.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{File, Metadata, OpenOptions},
    io::{Cursor, Read},
    path::Path,
};
pub const MAX_QUARANTINE_RECORDS: u64 = 1024;
pub const MAX_QUARANTINE_BYTES: u64 = 1048576;
pub const MAX_QUARANTINE_RECORD_BYTES: usize = 2048;
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuarantineReason {
    InvalidValues,
    DuplicateObjectKey,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuarantineRecord {
    schema_version: u32,
    reason: QuarantineReason,
    record_ordinal: u64,
    decoded_byte_offset: u64,
    record_sha256: String,
}
fn hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl QuarantineRecord {
    pub fn new(
        reason: QuarantineReason,
        record_ordinal: u64,
        decoded_byte_offset: u64,
        record_sha256: String,
    ) -> Result<Self> {
        let record = Self {
            schema_version: 1,
            reason,
            record_ordinal,
            decoded_byte_offset,
            record_sha256,
        };
        record.validate()?;
        Ok(record)
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == 1
                && self.record_ordinal > 0
                && self.decoded_byte_offset > 0
                && hex(&self.record_sha256),
            "invalid bounded quarantine diagnostic"
        );
        Ok(())
    }
}
#[derive(Debug, Clone)]
pub struct QuarantineSummary {
    pub records: u64,
    pub bytes: u64,
    pub sha256: String,
    pub seen: u64,
}
fn same_file(before: &Metadata, after: &Metadata) -> bool {
    if !before.is_file() || !after.is_file() || before.len() != after.len() {return false;}
    #[cfg(unix)] {
        use std::os::unix::fs::MetadataExt;
        before.nlink()==1 && after.nlink()==1 && before.dev()==after.dev() && before.ino()==after.ino()
            && before.mtime()==after.mtime() && before.mtime_nsec()==after.mtime_nsec()
            && before.ctime()==after.ctime() && before.ctime_nsec()==after.ctime_nsec()
    }
    #[cfg(not(unix))] {before.modified().ok()==after.modified().ok()}
}
/// Format1/2 retain their old EOF contract. Format3 cannot claim normalization
/// completeness after a skipped record, even when its supplied input reached EOF.
pub fn manifest_quarantine(manifest: &Value) -> Result<Option<QuarantineSummary>> {
    if manifest["format_version"] == 1 || manifest["format_version"] == 2 {
        ensure!(
            manifest["source_scan_complete"] == true,
            "source is not a verified normalized extract"
        );
        return Ok(None);
    }
    ensure!(
        manifest["format_version"].as_u64() == Some(3)
            && manifest["source"] == "spansh"
            && manifest["source_scan_complete"] == false
            && manifest["source_eof_verified"] == true
            && manifest["normalization_complete"] == false,
        "unsupported partial prepared-source disposition"
    );
    let records = manifest["quarantined_records"]
        .as_u64()
        .context("quarantine count missing")?;
    let seen = manifest["systems_scanned"]
        .as_u64()
        .context("source record count missing")?;
    let accepted = manifest["systems_accepted"]
        .as_u64()
        .context("accepted source count missing")?;
    let q = &manifest["quarantine"];
    ensure!(
        q.as_object().is_some_and(|object| object.len() == 3
            && object
                .keys()
                .all(|key| matches!(key.as_str(), "version" | "bytes" | "sha256"))),
        "invalid closed quarantine summary"
    );
    let bytes = q["bytes"].as_u64().context("quarantine bytes missing")?;
    let sha256 = q["sha256"].as_str().context("quarantine digest missing")?;
    ensure!(
        (1..=MAX_QUARANTINE_RECORDS).contains(&records)
            && (1..=MAX_QUARANTINE_BYTES).contains(&bytes)
            && q["version"].as_u64() == Some(1)
            && hex(sha256)
            && accepted.checked_add(records) == Some(seen)
            && manifest["systems_selected"]
                .as_u64()
                .is_some_and(|v| v <= accepted)
            && manifest["normalizer_revision"]
                .as_u64()
                .is_some_and(|v| (4..=65535).contains(&v)),
        "invalid bounded quarantine disposition"
    );
    Ok(Some(QuarantineSummary {
        records,
        bytes,
        sha256: sha256.into(),
        seen,
    }))
}
pub fn verify_quarantine(
    directory: &Path,
    summary: &QuarantineSummary,
    check: &impl Fn() -> Result<()>,
) -> Result<()> {
    ensure!(
        (1..=MAX_QUARANTINE_RECORDS).contains(&summary.records)
            && (1..=MAX_QUARANTINE_BYTES).contains(&summary.bytes)
            && summary.seen >= summary.records
            && hex(&summary.sha256),
        "invalid bounded quarantine summary"
    );
    check()?;
    let path = directory.join("quarantine.jsonl");
    let entry=path.symlink_metadata()?;
    ensure!(
        entry.is_file()&&entry.len()==summary.bytes,
        "quarantine diagnostics must be a regular file of the declared size"
    );
    let mut options=OpenOptions::new();options.read(true);
    #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt;options.custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK);}
    let mut file:File=options.open(&path)?;let opened=file.metadata()?;
    ensure!(same_file(&entry,&opened),"quarantine diagnostic file identity changed");
    let mut bytes = vec![];
    crate::Checked {
        inner: &mut file,
        check,
    }
    .take(summary.bytes + 1)
    .read_to_end(&mut bytes)?;
    ensure!(same_file(&opened,&file.metadata()?)&&same_file(&opened,&path.symlink_metadata()?),"quarantine diagnostic file changed during inspection");
    ensure!(
        bytes.len() as u64 == summary.bytes && crate::sha256_hex(&bytes) == summary.sha256,
        "quarantine diagnostics changed or exceed declared bound"
    );
    let mut reader = crate::JsonlReader::new(
        Cursor::new(bytes),
        MAX_QUARANTINE_RECORD_BYTES,
        Some(summary.bytes),
    )?;
    let (mut count, mut ordinal, mut offset) = (0, 0, 0);
    while let Some(line) = reader.read_record()? {
        check()?;
        let record: QuarantineRecord = serde_json::from_slice(&line)
            .map_err(|_| anyhow::anyhow!("invalid redacted quarantine diagnostic"))?;
        record.validate()?;
        count += 1;
        ensure!(
            count <= summary.records
                && record.record_ordinal > ordinal
                && record.record_ordinal <= summary.seen
                && record.decoded_byte_offset > offset,
            "invalid quarantine diagnostic order/count"
        );
        ordinal = record.record_ordinal;
        offset = record.decoded_byte_offset;
    }
    reader.finish()?;
    ensure!(
        count == summary.records,
        "quarantine diagnostic count mismatch"
    );
    check()?;
    Ok(())
}
