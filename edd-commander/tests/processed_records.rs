//! Processed records are compared with the archive each time they are read.

#![cfg(unix)]

use anyhow::{Context, Result, ensure};
use edd_commander::*;
use edd_commander_state::{CheckpointBounds, LEGACY_PARSER_VERSION, REDUCER_VERSION};
use edd_domain::{CollectorId, CommanderId};
use edd_journal_archive::StoredRecord;
use edd_journal_protocol::JournalRecord;
use edd_test_support::IsolatedPostgres;
use serde_json::json;
use sqlx::PgConnection;
use std::{
	fs,
	os::unix::fs::{DirBuilderExt, PermissionsExt},
	path::Path,
	time::Duration,
};

fn record(sequence: u64) -> StoredRecord {
	let mut record = JournalRecord {
		sequence,
		event_id: String::new(),
		file_id: "processed-records".into(),
		byte_offset: sequence * 4096,
		raw_line: format!(
			"{}\n",
			json!({"event": "Music", "timestamp": "2026-11-01T00:00:00Z", "ignored": sequence})
		),
	};
	record.event_id = record.expected_event_id();
	StoredRecord {
		record,
		received_at_unix: 100,
	}
}

fn profile() -> Result<CommanderProfile> {
	Ok(CommanderProfile {
		profile_id: uuid::Uuid::new_v4(),
		commander_id: CommanderId::new("processed-records")?,
		collector_id: CollectorId::new("fixture")?,
		stream_id: "fixture-stream".into(),
		max_history_records: 64,
		max_raw_bytes: 2 * 1024 * 1024,
		max_archive_bytes: 2 * 1024 * 1024,
		max_artifacts: 64,
		checkpoint: CheckpointBounds {
			max_bytes: 1024 * 1024,
			max_material_items_per_category: 512,
			max_material_name_bytes: 128,
			max_exploration_systems: 128,
			max_exploration_bodies_per_system: 128,
			max_warning_codes: 64,
		},
	})
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
	fs::write(path, bytes)?;
	Ok(fs::set_permissions(
		path,
		fs::Permissions::from_mode(0o600),
	)?)
}

/// An open archive with two processed records in one batch file.
async fn open(db: &mut PgConnection, database: &str, root: &Path) -> Result<OnlineArchive> {
	migrate(db).await?;
	let profile = profile()?;
	configure_profile(db, &profile).await?;
	sqlx::query(
		"INSERT INTO edda_commander.role_binding(singleton, version, profile_id, roles)
			VALUES (true, 1, $1::text::uuid, $2)",
	)
	.bind(profile.profile_id.to_string())
	.bind(serde_json::to_value(CommanderRoles::with_prefix(database))?)
	.execute(&mut *db)
	.await?;
	for dir in [root, &root.join("records"), &root.join("batches")] {
		fs::DirBuilder::new().mode(0o700).create(dir)?;
	}
	write(&root.join("store.lock"), b"")?;
	write(
		&root.join("enrollment.json"),
		br#"{"collector_id":"fixture","stream_id":"fixture-stream"}"#,
	)?;
	bootstrap_archive(db, root, 60).await?;
	let generation = new_generation(db, LEGACY_PARSER_VERSION, REDUCER_VERSION).await?;
	replay_generation(db, root, generation, 60).await?;
	activate_runtime_generation(db, generation, None).await?;
	let authority = prepare_api(db, root, 60).await?;
	let archive = OnlineArchive::open(db, root, &authority).await?;
	archive.append(db, &[record(1), record(2)]).await?;
	archive.tick_with_records(db).await?;
	Ok(archive)
}

async fn refusal(archive: &OnlineArchive, db: &mut PgConnection) -> Result<String> {
	let read = archive.read_processed_records(db, 0).await;
	Ok(read.err().context("the read was accepted")?.to_string())
}

async fn set_authority(db: &mut PgConnection, id: &str) -> Result<()> {
	sqlx::query("UPDATE edda_commander.api_authority SET authority_id = $1::text::uuid")
		.bind(id)
		.execute(db)
		.await?;
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn processed_records_are_checked_against_the_archive_each_time() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let root = pg.root().join("archive");
	let archive = open(&mut db, database.name(), &root).await?;
	let expected = (2, vec![record(1), record(2)]);
	ensure!(archive.read_processed_records(&mut db, 0).await? == expected);
	ensure!(archive.read_processed_records(&mut db, 2).await? == (2, Vec::new()));
	ensure!(archive.read_processed_records(&mut db, 3).await.is_err());

	// The index describes another record, or points outside of the file.
	for (column, wrong, right, reason) in [
		("received_at_unix", 101, 100, "metadata differs"),
		("record_index", 255, 1, "outside artifact"),
	] {
		let set = |value: i32| {
			sqlx::AssertSqlSafe(format!(
				"UPDATE edda_commander.raw_index SET {column} = {value} \
				WHERE source_sequence = 2"
			))
		};
		sqlx::raw_sql(set(wrong)).execute(&mut db).await?;
		let error = refusal(&archive, &mut db).await?;
		ensure!(error.contains(reason), "{column}: {error}");
		sqlx::raw_sql(set(right)).execute(&mut db).await?;
		ensure!(archive.read_processed_records(&mut db, 0).await? == expected);
	}

	// The same records in other bytes, so only the hash and the length tell.
	let key: String = sqlx::query_scalar(
		"SELECT artifact_key FROM edda_commander.raw_index WHERE source_sequence = 2",
	)
	.fetch_one(&mut db)
	.await?;
	let path = root.join("batches").join(key);
	let exact = fs::read(&path)?;
	fs::write(&path, [exact.as_slice(), b" "].concat())?;
	let error = refusal(&archive, &mut db).await?;
	ensure!(error.contains("artifact differs"), "{error}");
	fs::write(&path, &exact)?;
	ensure!(archive.read_processed_records(&mut db, 0).await? == expected);

	let authority: String =
		sqlx::query_scalar("SELECT authority_id::text FROM edda_commander.api_authority")
			.fetch_one(&mut db)
			.await?;
	set_authority(&mut db, &uuid::Uuid::new_v4().to_string()).await?;
	let error = refusal(&archive, &mut db).await?;
	ensure!(error.contains("authority changed"), "{error}");
	set_authority(&mut db, &authority).await?;

	// The authority changes between the first check and the read of the index.
	let mut other = database.connect().await?;
	let reader: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut db)
		.await?;
	sqlx::raw_sql("BEGIN; LOCK TABLE edda_commander.raw_index IN ACCESS EXCLUSIVE MODE")
		.execute(&mut other)
		.await?;
	let change = async {
		let waits = "SELECT EXISTS (SELECT FROM pg_locks WHERE pid = $1 AND NOT granted)";
		while !sqlx::query_scalar(waits)
			.bind(reader)
			.fetch_one(&mut other)
			.await?
		{
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
		set_authority(&mut other, &uuid::Uuid::new_v4().to_string()).await?;
		sqlx::query("COMMIT").execute(&mut other).await?;
		anyhow::Ok(())
	};
	let both = async { tokio::join!(refusal(&archive, &mut db), change) };
	let (error, changed) = tokio::time::timeout(Duration::from_secs(30), both).await?;
	changed?;
	let error = error?;
	ensure!(error.contains("changed during"), "{error}");

	archive.close(&mut db).await?;
	drop((db, other));
	pg.stop().await
}
