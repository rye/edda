//! The indexed receipts and the record files they were read from.
//!
//! [`reconcile_artifacts`] and [`check_prefix`] add the rows they read to the snapshot's
//! metadata digest, so their order and the order of their rows are part of the backup
//! format.
use super::{absorb, budget};
use crate::{
	ArtifactDescriptor, RebindLimits, RecordMetadata, archive::OfflineArchive, record_metadata,
	repository::sha,
};
use anyhow::{Context, Result, ensure};
use edd_journal_archive::ArtifactKind;
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::{PgConnection, Row};
use std::{collections::BTreeMap, time::Instant};

/// What the progress row says the archive holds.
pub(super) struct Totals {
	pub records: u64,
	pub raw_bytes: u64,
	pub artifacts: u64,
	pub archive_bytes: u64,
}

/// Compares every record file with its artifact row and its receipt rows.
#[expect(
	clippy::too_many_lines,
	reason = "Its statements are more than its lines used to show; it should be split"
)]
pub(super) async fn reconcile_artifacts(
	db: &mut PgConnection,
	archive: &OfflineArchive,
	metadata: &mut Sha256,
	totals: &Totals,
	limits: &RebindLimits,
	started: Instant,
) -> Result<()> {
	let mut last_kind = None;
	let mut last_key = String::new();
	let mut seen_artifacts = 0u64;
	let mut seen_bytes = 0u64;
	let mut visits = 0u64;
	let mut canonical_records = 0u64;
	let mut canonical_bytes = 0u64;
	loop {
		budget(started, limits.max_seconds)?;
		let row = sqlx::query(
			"SELECT kind,key,sha256,bytes,records,pg_catalog.to_jsonb(a) AS body \
			FROM edda_commander.artifact a WHERE (kind,key)>($1,$2) \
			ORDER BY kind,key LIMIT 1",
		)
		.bind(last_kind.map_or("", ArtifactKind::as_str))
		.bind(&last_key)
		.fetch_optional(&mut *db)
		.await?;
		let Some(row) = row else { break };
		let kind = row.get::<&str, _>("kind").parse()?;
		last_kind = Some(kind);
		last_key = row.get("key");
		let declared = ArtifactDescriptor {
			kind,
			key: last_key.clone(),
			sha256: row.get("sha256"),
			bytes: u64::try_from(row.get::<i64, _>("bytes"))?,
			records: u32::try_from(row.get::<i32, _>("records"))?,
		};
		let (actual, records) = archive.artifact(kind, &last_key)?;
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
			seen_artifacts <= totals.artifacts
				&& seen_bytes <= totals.archive_bytes
				&& visits <= u64::from(limits.max_records),
			"commander artifact traversal capacity exceeded"
		);
		absorb(metadata, &row.get::<Value, _>("body"))?;
		let sequences: Vec<String> = records
			.iter()
			.map(|r| r.record.sequence.to_string())
			.collect();
		let rows = sqlx::query(
			"SELECT source_sequence::pg_catalog.text AS sequence,event_id,\
			pg_catalog.encode(file_id,'hex') AS file_id_hex,byte_offset::pg_catalog.text,\
			received_at_unix::pg_catalog.text,raw_bytes,record_sha256,record_index,\
			artifact_kind,artifact_key FROM edda_commander.raw_index \
			WHERE source_sequence IN(SELECT n::pg_catalog.numeric FROM \
			pg_catalog.unnest($1::pg_catalog.text[]) n)",
		)
		.bind(&sequences)
		.fetch_all(&mut *db)
		.await?;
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
					row.get::<&str, _>("artifact_kind")
						.parse::<ArtifactKind>()?,
					row.get::<String, _>("artifact_key"),
				),
			);
		}
		for (slot, record) in records.iter().enumerate() {
			let expected = record_metadata(record, u32::try_from(slot)?)?;
			let (stored, stored_kind, key) = index
				.get(&expected.sequence)
				.context("raw artifact has no SQL receipt metadata")?;
			let mut expected_value = serde_json::to_value(&expected)?;
			let mut stored_value = serde_json::to_value(stored)?;
			for value in [&mut expected_value, &mut stored_value] {
				if let Some(fields) = value.as_object_mut() {
					fields.remove("record_index");
				}
			}
			ensure!(
				expected_value == stored_value,
				"raw record differs from SQL receipt metadata"
			);
			if *stored_kind == kind
				&& key == &last_key
				&& stored.record_index == u32::try_from(slot)?
			{
				canonical_records += 1;
				canonical_bytes += record.record.raw_line.len() as u64;
			}
		}
	}
	ensure!(
		seen_artifacts == totals.artifacts
			&& seen_bytes == totals.archive_bytes
			&& canonical_records == totals.records
			&& canonical_bytes == totals.raw_bytes,
		"commander SQL/artifact canonical inventory differs"
	);
	Ok(())
}

/// Recomputes the chained hash over all `records` receipts and returns it.
///
/// This second, metadata-only pass verifies that every locator was seen, that
/// the sequence has no gap and that every stored prefix is exact.
pub(super) async fn check_prefix(
	db: &mut PgConnection,
	metadata: &mut Sha256,
	records: u64,
	started: Instant,
	max_seconds: u32,
) -> Result<String> {
	let mut after = 0u64;
	let mut prefix = "0".repeat(64);
	let mut checked = 0u64;
	loop {
		budget(started, max_seconds)?;
		let rows = sqlx::query(
			"SELECT source_sequence::pg_catalog.text AS sequence,record_sha256,prefix_sha256,\
			pg_catalog.to_jsonb(r) AS body \
			FROM edda_commander.raw_index r \
			WHERE source_sequence>$1::pg_catalog.text::pg_catalog.numeric \
			ORDER BY source_sequence LIMIT 256",
		)
		.bind(after.to_string())
		.fetch_all(&mut *db)
		.await?;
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
			absorb(metadata, &row.get::<Value, _>("body"))?;
			after = n;
			checked += 1;
			ensure!(
				checked <= records,
				"commander index contains unexpected records"
			);
		}
	}
	ensure!(
		checked == records && after == records,
		"commander index does not end at the received extent"
	);
	Ok(prefix)
}

/// Checks that the received records are one range from 1 to `through`, or none if that is
/// 0. Returns the digest of the ranges.
pub(super) async fn check_extents(db: &mut PgConnection, through: u64) -> Result<String> {
	// A second range means that there is a gap, so there is no need to read more.
	let extents = sqlx::query(
		"SELECT first_sequence::pg_catalog.text AS first,\
		last_sequence::pg_catalog.text AS last \
		FROM edda_commander.receipt_extent \
		ORDER BY first_sequence LIMIT 2",
	)
	.fetch_all(db)
	.await?;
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
	let ranges = if through == 0 {
		json!([])
	} else {
		json!([["1", through.to_string()]])
	};
	Ok(sha(serde_json::to_vec(&ranges)?))
}
