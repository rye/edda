//! What the index stores about records, without their text, and when a new state may be used.

#![cfg(unix)]
use anyhow::{Result, ensure};
use edd_commander::*;
use edd_commander_state::{Checkpoint, CheckpointBounds};
use edd_domain::{CollectorId, CommanderId};
use edd_journal_archive::{ArtifactKind, StoredRecord};
use edd_journal_protocol::{JournalRecord, event_id};
use edd_test_support::IsolatedPostgres;
use serde_json::json;
use sha2::{Digest, Sha256};
fn profile() -> Result<CommanderProfile> {
	Ok(CommanderProfile {
		profile_id: uuid::Uuid::new_v4(),
		commander_id: CommanderId::new("synthetic")?,
		collector_id: CollectorId::new("fixture")?,
		stream_id: "fixture-stream".into(),
		max_history_records: 100,
		max_raw_bytes: 1_048_576,
		max_archive_bytes: 2_097_152,
		max_artifacts: 100,
		checkpoint: CheckpointBounds {
			max_bytes: 1_048_576,
			max_material_items_per_category: 512,
			max_material_name_bytes: 128,
			max_exploration_systems: 128,
			max_exploration_bodies_per_system: 128,
			max_warning_codes: 64,
		},
	})
}
fn record(seq: u64) -> StoredRecord {
	let raw_line =
		"{\"event\":\"FutureOpaque\",\"literal_nul\":\"\\u0000\",\"huge\":184467440737095516160}\n"
			.to_string();
	let file_id = "fixture\0file".to_string();
	let byte_offset = seq * 4096;
	StoredRecord {
		record: JournalRecord {
			sequence: seq,
			event_id: event_id(&file_id, byte_offset, &raw_line),
			file_id,
			byte_offset,
			raw_line,
		},
		received_at_unix: 100,
	}
}
fn artifact(record: &StoredRecord) -> Result<ArtifactDescriptor> {
	let bytes = serde_json::to_vec(record)?;
	Ok(ArtifactDescriptor {
		kind: ArtifactKind::Legacy,
		key: format!("{:020}.json", record.record.sequence),
		sha256: format!("{:x}", Sha256::digest(&bytes)),
		bytes: bytes.len() as u64,
		records: 1,
	})
}
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL bounded commander metadata/contiguous receipt proof"]
#[expect(
	clippy::too_many_lines,
	reason = "One proof observes metadata and the receipt prefix across successive repository writes"
)]
async fn metadata_is_private_bounded_immutable_and_never_a_raw_content_copy() -> Result<()> {
	let cluster = IsolatedPostgres::start().await?;
	let database = cluster.create_database().await?;
	let mut db = database.connect().await?;
	migrate(&mut db).await?;
	migrate(&mut db).await?;
	let configured = profile()?;
	configure_profile(&mut db, &configured).await?;
	configure_profile(&mut db, &configured).await?;
	let mut changed = configured.clone();
	changed.stream_id = "replacement".into();
	ensure!(configure_profile(&mut db, &changed).await.is_err());
	let two = record(2);
	index_artifact(&mut db, &artifact(&two)?, &[record_metadata(&two, 0)?]).await?;
	ensure!(advance_receipt(&mut db, 256).await?.received_through == "0");
	let one = record(1);
	let descriptor = artifact(&one)?;
	let meta = record_metadata(&one, 0)?;
	index_artifact(&mut db, &descriptor, std::slice::from_ref(&meta)).await?;
	ensure!(
		index_artifact(&mut db, &descriptor, &[meta])
			.await?
			.duplicates
			== 1
	);
	let advanced = advance_receipt(&mut db, 1).await?;
	ensure!(advanced.received_through == "1" && advanced.transport_gap);
	ensure!(advance_receipt(&mut db, 256).await?.received_through == "2");
	let page = raw_page(&mut db, 0, 256).await?;
	ensure!(
		page.len() == 2
			&& page[0].file_id_hex.contains("00")
			&& page[0].prefix_sha256 != page[1].prefix_sha256
	);
	let text: String = sqlx::query_scalar("SELECT edda_commander.raw_page(0,256)::text")
		.fetch_one(&mut db)
		.await?;
	ensure!(
		!text.contains("FutureOpaque") && !text.contains("literal_nul") && !text.contains("huge")
	);
	let raw_columns: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c \
		ON c.oid=a.attrelid JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE \
		n.nspname='edda_commander' AND a.attname IN ('raw_line','payload',\
		'raw_content'))",
	)
	.fetch_one(&mut db)
	.await?;
	ensure!(!raw_columns);
	let mut conflict = descriptor.clone();
	conflict.sha256 = "f".repeat(64);
	ensure!(
		index_artifact(&mut db, &conflict, &[record_metadata(&one, 0)?])
			.await
			.is_err()
	);
	ensure!(advance_receipt(&mut db, 257).await.is_err());
	let generation = new_generation(&mut db, 1, 1).await?;
	let unknown = |parser_version| {
		let mut checkpoint = Checkpoint::new(parser_version);
		for record in [&one, &two] {
			checkpoint.advance(Some(&json!({"event":"SyntheticFutureEvent"})), record);
		}
		checkpoint
	};
	let state = unknown(1);
	let prefix = page[1].prefix_sha256.as_str();
	ensure!(
		save_checkpoint(
			&mut db,
			generation,
			0,
			&"f".repeat(64),
			&state,
			&configured.checkpoint
		)
		.await
		.is_err()
	);
	ensure!(
		save_checkpoint(
			&mut db,
			generation,
			0,
			prefix,
			&state,
			&configured.checkpoint
		)
		.await?["status"]
			== "checkpointed"
	);
	ensure!(
		save_checkpoint(
			&mut db,
			generation,
			0,
			prefix,
			&state,
			&configured.checkpoint
		)
		.await?["status"]
			== "coalesced"
	);
	ensure!(
		activate_generation(&mut db, generation, None)
			.await
			.is_err(),
		"generation activated before explicit archive EOF"
	);
	sqlx::query("SELECT edda_commander.finish_bootstrap($1,$2)")
		.bind(2i64)
		.bind(i64::try_from(
			artifact(&one)?.bytes + artifact(&two)?.bytes,
		)?)
		.execute(&mut db)
		.await?;
	let first = activate_generation(&mut db, generation, None).await?;
	let corrected = new_generation(&mut db, u32::from(u16::MAX), 1).await?;
	let corrected_state = unknown(u32::from(u16::MAX));
	save_checkpoint(
		&mut db,
		corrected,
		0,
		prefix,
		&corrected_state,
		&configured.checkpoint,
	)
	.await?;
	ensure!(
		activate_generation(&mut db, corrected, None).await.is_err(),
		"activation CAS ignored the previous live generation"
	);
	let second = activate_generation(&mut db, corrected, Some(generation)).await?;
	ensure!(first["source_generation"] != second["source_generation"]);
	ensure!(read_generation(&mut db, generation).await?.unwrap().state == GenerationState::Retired);
	cluster.assert_storage_bound()?;
	Ok(())
}
