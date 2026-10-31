//! Optional, private raw-fact mirror of the durable ingestion archive.
//! No SSE dependency, audio, public-catalog mutation, or second game-state reducer.
use anyhow::{Context, Result, ensure};
use edda_journal_archive::ArchiveBatch as StoredBatch;
pub use edda_journal_archive::StoredRecord;
use edda_journal_protocol::{JournalRecord, MAX_BATCH_BYTES, MAX_BATCH_RECORDS, MAX_RECORD_BYTES};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
};

const MIGRATION: &str = include_str!("../../../migrations/0002_private_journal.sql");
const MAX_ARCHIVE_BYTES: u64 = (MAX_BATCH_BYTES * 2) as u64;
const MAX_TRANSACTION_RAW_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Enrollment {
    pub collector_id: String,
    pub stream_id: String,
}

#[derive(Clone)]
enum Location {
    Legacy(PathBuf),
    Batch { path: PathBuf, index: usize },
}

struct Metadata {
    sha256: String,
    location: Location,
}

/// Bounded metadata index plus at most one decoded artifact cache. Raw history is
/// read from immutable final archive files, never loaded into a whole-history Vec.
pub struct ArchiveIndex {
    pub enrollment: Enrollment,
    records: BTreeMap<u64, Metadata>,
    cache: Option<(PathBuf, Vec<StoredRecord>)>,
}

fn identifier(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.contains('\0')
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<T> {
    ensure!(
        fs::symlink_metadata(path)?.file_type().is_file(),
        "archive input must be a regular file"
    );
    ensure!(
        fs::metadata(path)?.len() <= limit,
        "archive file exceeds bounded read limit"
    );
    let bytes = edda_journal_archive::read_bytes(&mut fs::File::open(path)?, limit)?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn validate(stored: &StoredRecord) -> Result<()> {
    let record = &stored.record;
    ensure!(record.sequence > 0, "source sequence must start at one");
    ensure!(
        identifier(&record.file_id, 256),
        "invalid transport file identity"
    );
    ensure!(
        record.raw_line.len() <= MAX_RECORD_BYTES && record.raw_line.ends_with('\n'),
        "oversized or incomplete journal line"
    );
    ensure!(
        !record.raw_line[..record.raw_line.len() - 1].contains('\n'),
        "transport record contains multiple lines"
    );
    ensure!(
        record
            .byte_offset
            .checked_add(record.raw_line.len() as u64)
            .is_some(),
        "source offset overflow"
    );
    ensure!(
        record.expected_event_id() == record.event_id,
        "source record digest mismatch"
    );
    Ok(())
}

fn digest(stored: &StoredRecord) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(stored)?)))
}

impl ArchiveIndex {
    pub fn scan(directory: &Path, max_records: usize) -> Result<Self> {
        match fs::symlink_metadata(directory.join(".restore-incomplete")) {
            Ok(_) => {
                anyhow::bail!("restore archive is incomplete; explicit operator recovery required")
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        ensure!(
            (1..=5_000_000).contains(&max_records),
            "invalid metadata index bound"
        );
        let enrollment: Enrollment = read_json(&directory.join("enrollment.json"), 16 * 1024)
            .context("read existing durable archive enrollment")?;
        ensure!(
            identifier(&enrollment.collector_id, 128) && identifier(&enrollment.stream_id, 128),
            "invalid archive enrollment identity"
        );
        let mut index = Self {
            enrollment,
            records: BTreeMap::new(),
            cache: None,
        };
        let mut event_ids = HashMap::new();
        for folder in ["records", "batches"] {
            let path = directory.join(folder);
            if !path.exists() {
                continue;
            }
            for entry in fs::read_dir(&path)? {
                let file = entry?.path();
                if file.extension().and_then(|extension| extension.to_str()) != Some("json") {
                    continue;
                }
                if folder == "records" {
                    let stored: StoredRecord = read_json(&file, MAX_ARCHIVE_BYTES)?;
                    ensure!(
                        file.file_name().and_then(|name| name.to_str())
                            == Some(format!("{:020}.json", stored.record.sequence).as_str()),
                        "legacy archive filename/sequence mismatch"
                    );
                    index.insert(&stored, Location::Legacy(file), &mut event_ids, max_records)?;
                } else {
                    let batch = Self::batch(&file)?;
                    for (offset, stored) in batch.records.iter().enumerate() {
                        index.insert(
                            stored,
                            Location::Batch {
                                path: file.clone(),
                                index: offset,
                            },
                            &mut event_ids,
                            max_records,
                        )?;
                    }
                }
            }
        }
        Ok(index)
    }

    fn batch(path: &Path) -> Result<StoredBatch> {
        let batch: StoredBatch = read_json(path, MAX_ARCHIVE_BYTES)?;
        ensure!(
            batch.archive_version == edda_journal_archive::ARCHIVE_VERSION
                && !batch.records.is_empty()
                && batch.records.len() <= MAX_BATCH_RECORDS,
            "unsupported or invalid archive batch"
        );
        Ok(batch)
    }

    fn insert(
        &mut self,
        stored: &StoredRecord,
        location: Location,
        events: &mut HashMap<String, u64>,
        max_records: usize,
    ) -> Result<()> {
        validate(stored)?;
        let sha256 = digest(stored)?;
        if let Some(existing) = self.records.get(&stored.record.sequence) {
            ensure!(
                existing.sha256 == sha256,
                "conflicting source sequence in archive"
            );
            return Ok(()); // exact duplicate facts are harmless; never overwrite
        }
        ensure!(
            !events.contains_key(&stored.record.event_id),
            "source event identity assigned to multiple sequences"
        );
        ensure!(
            self.records.len() < max_records,
            "archive metadata index reached configured record bound"
        );
        events.insert(stored.record.event_id.clone(), stored.record.sequence);
        self.records
            .insert(stored.record.sequence, Metadata { sha256, location });
        Ok(())
    }

    pub fn source_records(&self) -> usize {
        self.records.len()
    }
    pub fn highest_sequence(&self) -> u64 {
        self.records
            .last_key_value()
            .map_or(0, |(sequence, _)| *sequence)
    }

    fn read_record(&mut self, sequence: u64) -> Result<StoredRecord> {
        let meta = self
            .records
            .get(&sequence)
            .context("source record unavailable")?;
        let expected = meta.sha256.clone();
        let stored = match meta.location.clone() {
            Location::Legacy(path) => read_json(&path, MAX_ARCHIVE_BYTES)?,
            Location::Batch { path, index } => {
                if !self
                    .cache
                    .as_ref()
                    .is_some_and(|(cached, _)| cached == &path)
                {
                    self.cache = Some((path.clone(), Self::batch(&path)?.records));
                }
                self.cache
                    .as_ref()
                    .and_then(|(_, records)| records.get(index))
                    .cloned()
                    .context("archive locator became invalid")?
            }
        };
        ensure!(
            digest(&stored)? == expected,
            "source record changed after archive snapshot"
        );
        Ok(stored)
    }

    fn contiguous_batch(&mut self, after: u64, max_records: usize) -> Result<Vec<StoredRecord>> {
        let mut output = Vec::new();
        let mut bytes = 0usize;
        let mut sequence = after;
        while output.len() < max_records {
            let Some(next) = sequence.checked_add(1) else {
                break;
            };
            if !self.records.contains_key(&next) {
                break;
            }
            let record = self.read_record(next)?;
            if bytes + record.record.raw_line.len() > MAX_TRANSACTION_RAW_BYTES {
                break;
            }
            bytes += record.record.raw_line.len();
            output.push(record);
            sequence = next;
        }
        Ok(output)
    }
}

/// Convenience metadata is explicitly secondary to the exact raw bytes.
struct Facts {
    raw_line: Option<String>,
    payload: Option<String>,
    parse_status: &'static str,
    event_kind: Option<String>,
    observed_at: Option<String>,
}

fn text_hint(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| text.len() <= 128 && !text.contains('\0'))
        .map(str::to_owned)
}

impl Facts {
    fn from_record(stored: &StoredRecord) -> Self {
        let raw = &stored.record.raw_line;
        let parsed = serde_json::from_str::<Value>(raw).ok();
        Self {
            raw_line: (!raw.contains('\0')).then(|| raw.clone()),
            payload: parsed.as_ref().map(|_| raw.clone()),
            parse_status: if parsed.is_some() {
                "json"
            } else {
                "malformed_json"
            },
            event_kind: parsed
                .as_ref()
                .and_then(|value| text_hint(value.get("event"))),
            observed_at: parsed
                .as_ref()
                .and_then(|value| text_hint(value.get("timestamp"))),
        }
    }
}

pub async fn migrate(db: &mut PgConnection) -> Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(734781942)")
        .execute(&mut *tx)
        .await?;
    sqlx::raw_sql("CREATE SCHEMA IF NOT EXISTS edda_private; REVOKE ALL ON SCHEMA edda_private FROM PUBLIC; CREATE TABLE IF NOT EXISTS edda_private.schema_migration(version integer PRIMARY KEY,sha256 text NOT NULL);")
        .execute(&mut *tx).await?;
    let sha256 = format!("{:x}", Sha256::digest(MIGRATION.as_bytes()));
    let existing: Option<String> =
        sqlx::query_scalar("SELECT sha256 FROM edda_private.schema_migration WHERE version=1")
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(existing) = existing {
        ensure!(
            existing == sha256,
            "private migration checksum differs; refusing schema drift"
        );
    } else {
        sqlx::raw_sql(MIGRATION).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO edda_private.schema_migration VALUES(1,$1)")
            .bind(sha256)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct ProjectionReport {
    pub collector_id: String,
    pub stream_id: String,
    pub projected_through: String,
    pub source_records: usize,
    pub inserted: u64,
    pub duplicates: u64,
    pub verified_existing: u64,
    pub waiting_for_sequence: Option<String>,
    pub raw_authority: &'static str,
    pub projection: &'static str,
}

const ROW_COLUMNS: &str = "source_sequence::text AS sequence,event_id,file_id,byte_offset::text AS byte_offset,received_at_unix::text AS received_at_unix,archive_record_sha256,raw_bytes,raw_line,payload::text AS payload,parse_status,event_kind,observed_at";

fn verify_row(row: &sqlx::postgres::PgRow, archive: &ArchiveIndex) -> Result<u64> {
    let sequence: u64 = row.try_get::<String, _>("sequence")?.parse()?;
    let bytes: Vec<u8> = row.try_get("raw_bytes")?;
    let stored = StoredRecord {
        record: JournalRecord {
            sequence,
            event_id: row.try_get("event_id")?,
            file_id: row.try_get("file_id")?,
            byte_offset: row.try_get::<String, _>("byte_offset")?.parse()?,
            raw_line: String::from_utf8(bytes).context("SQL raw facts contain non-UTF8 bytes")?,
        },
        received_at_unix: row.try_get::<String, _>("received_at_unix")?.parse()?,
    };
    validate(&stored)?;
    let expected = archive
        .records
        .get(&sequence)
        .context("already-projected source history is missing from archive")?;
    let stored_hash: String = row.try_get("archive_record_sha256")?;
    ensure!(
        digest(&stored)? == expected.sha256 && stored_hash == expected.sha256,
        "archive/SQL fact conflict; no cursor or facts overwritten"
    );
    let facts = Facts::from_record(&stored);
    ensure!(
        row.try_get::<Option<String>, _>("raw_line")? == facts.raw_line
            && row.try_get::<Option<String>, _>("payload")? == facts.payload
            && row.try_get::<String, _>("parse_status")? == facts.parse_status
            && row.try_get::<Option<String>, _>("event_kind")? == facts.event_kind
            && row.try_get::<Option<String>, _>("observed_at")? == facts.observed_at,
        "SQL convenience fields conflict with authoritative raw facts"
    );
    Ok(sequence)
}

async fn verify_prefix(
    db: &mut PgConnection,
    archive: &ArchiveIndex,
    mut after: u64,
    through: u64,
    batch_size: usize,
) -> Result<u64> {
    let mut verified = 0;
    while after < through {
        // At most 16 MiB raw source per verification query even for maximum-size lines.
        let rows = sqlx::query(&format!("SELECT {ROW_COLUMNS} FROM edda_private.journal_event WHERE collector_id=$1 AND stream_id=$2 AND source_sequence>($3::text)::numeric AND source_sequence<=($4::text)::numeric ORDER BY source_sequence LIMIT $5"))
            .bind(&archive.enrollment.collector_id).bind(&archive.enrollment.stream_id)
            .bind(after.to_string()).bind(through.to_string()).bind(batch_size.min(16) as i64)
            .fetch_all(&mut *db).await?;
        ensure!(
            !rows.is_empty(),
            "SQL cursor exceeds its stored contiguous facts"
        );
        for row in rows {
            let sequence = verify_row(&row, archive)?;
            ensure!(
                after.checked_add(1) == Some(sequence),
                "SQL fact prefix contains a gap"
            );
            after = sequence;
            verified += 1;
        }
    }
    Ok(verified)
}

/// Presence probe only; no private raw metadata is fetched or verified.
pub async fn archive_mirror_present(db: &mut PgConnection) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT pg_catalog.to_regclass('edda_private.journal_stream') IS NOT NULL",
    )
    .fetch_one(db)
    .await?)
}
/// Read-only consistency port for a locked, offline single-archive backup.
/// Other enrolled streams are refused rather than omitting their raw authority.
pub async fn verify_archive_mirror(db: &mut PgConnection, archive: &ArchiveIndex) -> Result<Value> {
    if !archive_mirror_present(db).await? {
        return Ok(json!({"present":false,"raw_authority":"filesystem_archive"}));
    }
    let sha: Option<String> =
        sqlx::query_scalar("SELECT sha256 FROM edda_private.schema_migration WHERE version=1")
            .fetch_optional(&mut *db)
            .await?;
    ensure!(
        sha.as_deref() == Some(format!("{:x}", Sha256::digest(MIGRATION.as_bytes())).as_str()),
        "private mirror migration does not match backup reader"
    );
    let other:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_private.journal_stream WHERE (collector_id,stream_id)<>($1,$2))")
        .bind(&archive.enrollment.collector_id).bind(&archive.enrollment.stream_id).fetch_one(&mut *db).await?;
    ensure!(
        !other,
        "single-archive backup cannot cover another private stream"
    );
    let cursor:Option<String>=sqlx::query_scalar("SELECT projected_through::text FROM edda_private.journal_stream WHERE collector_id=$1 AND stream_id=$2")
        .bind(&archive.enrollment.collector_id).bind(&archive.enrollment.stream_id).fetch_optional(&mut *db).await?;
    let through: u64 = cursor.as_deref().unwrap_or("0").parse()?;
    let outside:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edda_private.journal_event WHERE source_sequence>($1::text)::numeric)")
        .bind(through.to_string()).fetch_one(&mut *db).await?;
    ensure!(
        !outside,
        "private mirror facts exceed their contiguous checkpoint"
    );
    let verified = verify_prefix(db, archive, 0, through, 16).await?;
    Ok(
        json!({"present":true,"projected_through":through.to_string(),"verified_records":verified,"source_records":archive.source_records(),"raw_authority":"filesystem_archive","schema_sha256":sha}),
    )
}

/// Mirrors one frozen source scan using bounded transactions. A failed transaction
/// cannot advance the cursor, and a source gap is never treated as a deletion.
pub async fn project_once(
    db: &mut PgConnection,
    archive: &mut ArchiveIndex,
    batch_size: usize,
) -> Result<ProjectionReport> {
    ensure!((1..=256).contains(&batch_size), "batch size must be 1–256");
    let mut report = ProjectionReport {
        collector_id: archive.enrollment.collector_id.clone(),
        stream_id: archive.enrollment.stream_id.clone(),
        projected_through: "0".into(),
        source_records: archive.source_records(),
        inserted: 0,
        duplicates: 0,
        verified_existing: 0,
        waiting_for_sequence: None,
        raw_authority: "filesystem_archive",
        projection: "raw_facts_only",
    };
    let lock_key = format!(
        "edda-private-journal:{}:{}:{}",
        report.collector_id.len(),
        report.collector_id,
        report.stream_id
    );
    let mut verified_through = 0u64;
    loop {
        let mut tx = db.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(&lock_key)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO edda_private.journal_stream(collector_id,stream_id) VALUES($1,$2) ON CONFLICT DO NOTHING")
            .bind(&report.collector_id).bind(&report.stream_id).execute(&mut *tx).await
            .context("open private stream; run the explicit projector migrate command first")?;
        let cursor: String = sqlx::query_scalar("SELECT projected_through::text FROM edda_private.journal_stream WHERE collector_id=$1 AND stream_id=$2 FOR UPDATE")
            .bind(&report.collector_id).bind(&report.stream_id).fetch_one(&mut *tx).await?;
        let cursor: u64 = cursor.parse()?;
        ensure!(
            cursor >= verified_through,
            "private cursor moved backwards during projection"
        );
        report.verified_existing +=
            verify_prefix(&mut tx, archive, verified_through, cursor, batch_size).await?;
        let records = archive.contiguous_batch(cursor, batch_size)?;
        if records.is_empty() {
            report.projected_through = cursor.to_string();
            if archive.highest_sequence() > cursor {
                report.waiting_for_sequence =
                    cursor.checked_add(1).map(|sequence| sequence.to_string());
            }
            tx.commit().await?;
            return Ok(report);
        }
        let mut last = cursor;
        let mut inserted = 0;
        let mut duplicates = 0;
        for stored in records {
            let record = &stored.record;
            let facts = Facts::from_record(&stored);
            let result = sqlx::query("INSERT INTO edda_private.journal_event(collector_id,stream_id,source_sequence,event_id,file_id,byte_offset,received_at_unix,archive_record_sha256,raw_bytes,raw_line,payload,parse_status,event_kind,observed_at) VALUES($1,$2,($3::text)::numeric,$4,$5,($6::text)::numeric,($7::text)::numeric,$8,$9,$10,($11::text)::json,$12,$13,$14) ON CONFLICT DO NOTHING")
                .bind(&report.collector_id).bind(&report.stream_id).bind(record.sequence.to_string())
                .bind(&record.event_id).bind(&record.file_id).bind(record.byte_offset.to_string())
                .bind(stored.received_at_unix.to_string()).bind(digest(&stored)?)
                .bind(record.raw_line.as_bytes()).bind(&facts.raw_line).bind(&facts.payload)
                .bind(facts.parse_status).bind(&facts.event_kind).bind(&facts.observed_at)
                .execute(&mut *tx).await?;
            if result.rows_affected() == 1 {
                inserted += 1;
            } else {
                let existing = sqlx::query(&format!("SELECT {ROW_COLUMNS} FROM edda_private.journal_event WHERE collector_id=$1 AND stream_id=$2 AND source_sequence=($3::text)::numeric"))
                    .bind(&report.collector_id).bind(&report.stream_id).bind(record.sequence.to_string())
                    .fetch_optional(&mut *tx).await?.context("event identity is already assigned to a different SQL sequence")?;
                verify_row(&existing, archive)?;
                duplicates += 1;
            }
            last = record.sequence;
        }
        let updated = sqlx::query("UPDATE edda_private.journal_stream SET projected_through=($3::text)::numeric,updated_at=now() WHERE collector_id=$1 AND stream_id=$2 AND projected_through=($4::text)::numeric")
            .bind(&report.collector_id).bind(&report.stream_id).bind(last.to_string()).bind(cursor.to_string())
            .execute(&mut *tx).await?;
        ensure!(
            updated.rows_affected() == 1,
            "private cursor changed concurrently"
        );
        tx.commit().await?;
        report.inserted += inserted;
        report.duplicates += duplicates;
        // Facts from this transaction are already verified against the source.
        verified_through = last;
    }
}

pub async fn status(db: &mut PgConnection, collector_id: &str, stream_id: &str) -> Result<Value> {
    ensure!(
        identifier(collector_id, 128) && identifier(stream_id, 128),
        "invalid private stream identity"
    );
    let cursor: Option<String> = sqlx::query_scalar("SELECT projected_through::text FROM edda_private.journal_stream WHERE collector_id=$1 AND stream_id=$2")
        .bind(collector_id).bind(stream_id).fetch_optional(&mut *db).await?;
    let stored: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM edda_private.journal_event WHERE collector_id=$1 AND stream_id=$2",
    )
    .bind(collector_id)
    .bind(stream_id)
    .fetch_one(&mut *db)
    .await?;
    Ok(
        json!({"collector_id":collector_id,"stream_id":stream_id,"projected_through":cursor,
        "stored_events":stored,"raw_authority":"filesystem_archive","projection":"raw_facts_only"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use edda_journal_protocol::event_id;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "edda-private-journal-test-{}",
                uuid::Uuid::new_v4()
            ));
            fs::create_dir_all(path.join("records")).unwrap();
            fs::create_dir_all(path.join("batches")).unwrap();
            fs::write(
                path.join("enrollment.json"),
                br#"{"collector_id":"synthetic","stream_id":"stream"}"#,
            )
            .unwrap();
            Self(path)
        }
        fn legacy(&self, stored: &StoredRecord) {
            fs::write(
                self.0
                    .join("records")
                    .join(format!("{:020}.json", stored.record.sequence)),
                serde_json::to_vec(stored).unwrap(),
            )
            .unwrap();
        }
        fn batch(&self, records: Vec<StoredRecord>) {
            fs::write(
                self.0
                    .join("batches")
                    .join(format!("{}.json", uuid::Uuid::new_v4())),
                serde_json::to_vec(&StoredBatch {
                    archive_version: 1,
                    records,
                })
                .unwrap(),
            )
            .unwrap();
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn record(sequence: u64, raw: &str) -> StoredRecord {
        let raw_line = format!("{raw}\n");
        let file_id = "synthetic-file".to_owned();
        let byte_offset = sequence * 100;
        StoredRecord {
            record: JournalRecord {
                sequence,
                event_id: event_id(&file_id, byte_offset, &raw_line),
                file_id,
                byte_offset,
                raw_line,
            },
            received_at_unix: 1_000,
        }
    }

    #[test]
    fn mixed_archives_plan_only_contiguous_bounded_prefix_and_reopen_idempotently() {
        let temp = Temp::new();
        temp.legacy(&record(
            1,
            r#"{"event":"Location","SystemAddress":18446744073709551615}"#,
        ));
        temp.batch(vec![
            record(2, r#"{"event":"Materials"}"#),
            record(4, r#"{"event":"Future"}"#),
        ]);
        fs::write(temp.0.join("batches/.unfinished.tmp"), b"partial write").unwrap();
        let mut archive = ArchiveIndex::scan(&temp.0, 100).unwrap();
        assert_eq!(archive.source_records(), 3);
        assert_eq!(archive.highest_sequence(), 4);
        let first = archive.contiguous_batch(0, 256).unwrap();
        assert_eq!(
            first.iter().map(|r| r.record.sequence).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(archive.contiguous_batch(0, 1).unwrap().len(), 1);
        assert!(archive.contiguous_batch(2, 256).unwrap().is_empty());
        temp.batch(vec![record(3, r#"{"event":"Bounty","TotalReward":12}"#)]);
        let mut reopened = ArchiveIndex::scan(&temp.0, 100).unwrap();
        assert_eq!(
            reopened
                .contiguous_batch(2, 256)
                .unwrap()
                .iter()
                .map(|r| r.record.sequence)
                .collect::<Vec<_>>(),
            vec![3, 4]
        );
        assert_eq!(first[0], reopened.read_record(1).unwrap());
    }

    #[test]
    fn conflicts_and_invalid_input_fail_before_projection_planning() {
        let temp = Temp::new();
        let first = record(1, r#"{"event":"One"}"#);
        temp.legacy(&first);
        temp.batch(vec![first.clone()]); // exact source duplication is idempotent
        assert_eq!(
            ArchiveIndex::scan(&temp.0, 100).unwrap().source_records(),
            1
        );
        temp.batch(vec![record(1, r#"{"event":"Changed"}"#)]);
        assert!(ArchiveIndex::scan(&temp.0, 100).is_err());

        let temp = Temp::new();
        let mut duplicate_identity = first.clone();
        duplicate_identity.record.sequence = 2;
        temp.batch(vec![first.clone(), duplicate_identity]);
        assert!(ArchiveIndex::scan(&temp.0, 100).is_err());

        let temp = Temp::new();
        let mut invalid = record(2, r#"{"event":"Two"}"#);
        invalid.record.event_id = "bad-digest".into();
        temp.batch(vec![first, invalid]);
        assert!(ArchiveIndex::scan(&temp.0, 100).is_err());
    }

    #[test]
    fn source_rewrite_after_snapshot_fails_without_advancing_any_cursor() {
        let temp = Temp::new();
        temp.legacy(&record(1, r#"{"event":"Original"}"#));
        let mut archive = ArchiveIndex::scan(&temp.0, 100).unwrap();
        temp.legacy(&record(1, r#"{"event":"Rewritten"}"#));
        assert!(archive.contiguous_batch(0, 256).is_err());
        // Planning has no cursor mutation or source writes; a fresh scan explicitly
        // sees a different digest which SQL prefix verification must reject.
        let replacement = ArchiveIndex::scan(&temp.0, 100).unwrap();
        assert_ne!(archive.records[&1].sha256, replacement.records[&1].sha256);
    }

    #[test]
    fn metadata_and_artifact_limits_bound_memory_without_dropping_records() {
        let temp = Temp::new();
        temp.batch(vec![record(1, "{}"), record(2, "{}")]);
        assert!(ArchiveIndex::scan(&temp.0, 1).is_err());
        let temp = Temp::new();
        fs::write(
            temp.0.join("batches/oversized.json"),
            vec![b' '; MAX_ARCHIVE_BYTES as usize + 1],
        )
        .unwrap();
        assert!(ArchiveIndex::scan(&temp.0, 100).is_err());
    }

    #[test]
    fn unknown_json_numbers_and_nul_fields_remain_lossless_raw_facts() {
        let raw = r#"{"event":"Future","unknown":{"number":1e100000,"text":"\u0000"}}"#;
        let stored = record(1, raw);
        let facts = Facts::from_record(&stored);
        assert_eq!(facts.parse_status, "json");
        assert_eq!(
            facts.payload.as_deref(),
            Some(stored.record.raw_line.as_str())
        );
        assert_eq!(facts.event_kind.as_deref(), Some("Future"));
        let malformed = record(2, "bad JSON\0");
        let facts = Facts::from_record(&malformed);
        assert_eq!(facts.parse_status, "malformed_json");
        assert!(facts.raw_line.is_none() && facts.payload.is_none());
        assert!(malformed.record.raw_line.as_bytes().contains(&0));
        let facts = Facts::from_record(&record(3, r#"{"event":"\u0000","timestamp":"\u0000"}"#));
        assert_eq!(facts.parse_status, "json");
        assert!(facts.event_kind.is_none() && facts.observed_at.is_none());
        assert!(facts.payload.is_some());
    }
}
