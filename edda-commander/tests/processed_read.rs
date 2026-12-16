#![cfg(unix)]
use anyhow::{Context, Result, ensure};
use edda_commander::*;
use edda_domain::{CollectorId, CommanderId};
use edda_journal_protocol::JournalRecord;
use edda_test_support::IsolatedPostgres;
use serde_json::json;
use sqlx::{Connection, PgConnection};
use std::{fs, io::Write, path::Path, time::Duration};

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
	use std::os::unix::fs::OpenOptionsExt;
	let mut file = fs::OpenOptions::new()
		.create_new(true)
		.write(true)
		.mode(0o600)
		.open(path)?;
	file.write_all(bytes)?;
	file.sync_all()?;
	Ok(())
}
fn record(sequence: u64) -> StoredRecord {
	let mut record = JournalRecord {
		sequence,
		event_id: String::new(),
		file_id: "owned-context-fixture".into(),
		byte_offset: sequence * 4096,
		raw_line: format!(
			"{}\n",
			json!({"event":"Market","timestamp":"2026-11-01T00:00:00Z","MarketID":u64::MAX,"ignored":sequence})
		),
	};
	record.event_id = record.expected_event_id();
	StoredRecord {
		record,
		received_at_unix: 100,
	}
}
#[expect(
	clippy::too_many_lines,
	reason = "One bounded read proof tracks the same authority through successive durability states"
)]
async fn proof(pg: &IsolatedPostgres) -> Result<()> {
	use std::os::unix::fs::DirBuilderExt;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql("SET log_min_messages='panic'; SET log_min_error_statement='panic'; SET log_error_verbosity='terse'").execute(&mut db).await?;
	migrate(&mut db).await?;
	let profile = CommanderProfile {
		profile_id: uuid::Uuid::new_v4(),
		commander_id: CommanderId::new("owned-context")?,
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
	};
	configure_profile(&mut db, &profile).await?;
	// Runtime normally provisions this optional online-profile metadata.
	sqlx::query("INSERT INTO edda_commander.role_binding(singleton,version,profile_id,roles) VALUES(true,1,$1::text::uuid,$2)")
		.bind(profile.profile_id.to_string())
		.bind(serde_json::to_value(CommanderRoles::with_prefix(database.name()))?)
		.execute(&mut db).await?;
	let root = pg.root().join("processed-read-raw");
	for dir in [&root, &root.join("records"), &root.join("batches")] {
		fs::DirBuilder::new().mode(0o700).create(dir)?;
	}
	write(&root.join("store.lock"), b"")?;
	write(
		&root.join("enrollment.json"),
		br#"{"collector_id":"fixture","stream_id":"fixture-stream"}"#,
	)?;
	bootstrap_archive(&mut db, &root, 60).await?;
	let generation = new_generation(&mut db, PARSER_VERSION, REDUCER_VERSION).await?;
	replay_generation(&mut db, &root, generation, 60).await?;
	activate_runtime_generation(&mut db, generation, None).await?;
	let authority = prepare_api(&mut db, &root, 60).await?;
	let archive = OnlineArchive::open(&mut db, &root, &authority).await?;
	let mut borrowed = database.connect().await?;
	ensure!(
		archive
			.capture_processed_read_fence(&mut borrowed)
			.await
			.is_err()
	);
	let borrowed_locks: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM pg_locks WHERE pid=pg_backend_pid() AND locktype='advisory'",
	)
	.fetch_one(&mut borrowed)
	.await?;
	ensure!(
		borrowed_locks == 0,
		"read port acquired an unowned session lock"
	);
	let zero = archive.capture_processed_read_fence(&mut db).await?;
	ensure!(zero.processed_through() == 0);
	ensure!(
		archive
			.read_fenced_processed_page(&mut db, &zero, 0)
			.await?
			.records()
			.is_empty()
	);
	let initial = [record(1), record(2)];
	ensure!(serde_json::to_vec(&initial)?.len() <= 2 * 1024 * 1024);
	archive.append(&mut db, &initial).await?;
	archive.tick_with_records(&mut db).await?;
	let fence = archive.capture_processed_read_fence(&mut db).await?;
	ensure!(fence.processed_through() == 2 && fence.same_authority(&zero));
	ensure!(fence.profile() == &profile);
	let page = archive
		.read_fenced_processed_page(&mut db, &fence, 0)
		.await?;
	ensure!(page.records() == initial && page.after() == 0 && page.fence() == &fence);
	let selected = archive
		.read_fenced_processed_record(&mut db, &fence, 2)
		.await?;
	ensure!(selected.records() == &initial[1..] && selected.after() == 1);
	let first_bytes: i64 = sqlx::query_scalar(
		"SELECT a.bytes FROM edda_commander.raw_index r JOIN edda_commander.artifact a ON (a.kind,a.key)=(r.artifact_kind,r.artifact_key) WHERE r.source_sequence=1",
	)
	.fetch_one(&mut db)
	.await?;
	let charge = u64::try_from(first_bytes)? + 1;
	let mut budget = ProcessedReadBudget::new(3, 2, 2 * charge)?;
	let checked = archive
		.read_fenced_processed_page_with_budget(&mut db, &fence, 0, &mut budget)
		.await?;
	ensure!(checked.records() == page.records());
	ensure!(
		budget.usage()
			== ProcessedReadUsage {
				pages: 1,
				artifacts: 1,
				encoded_bytes_upper_bound: charge
			},
		"same-artifact page decoded more than once"
	);
	let checked = archive
		.read_fenced_processed_record_with_budget(&mut db, &fence, 2, &mut budget)
		.await?;
	ensure!(checked.records() == selected.records());
	ensure!(
		budget.usage()
			== ProcessedReadUsage {
				pages: 2,
				artifacts: 2,
				encoded_bytes_upper_bound: 2 * charge
			},
		"fresh selected read bypassed its work charge"
	);
	ensure!(
		archive
			.read_fenced_processed_page_with_budget(&mut db, &fence, 2, &mut budget)
			.await?
			.records()
			.is_empty()
	);
	ensure!(budget.usage().pages == 3 && budget.usage().artifacts == 2);
	let error = archive
		.read_fenced_processed_page_with_budget(&mut db, &fence, 0, &mut budget)
		.await
		.err()
		.context("exhausted pages accepted")?;
	ensure!(error.downcast_ref::<ProcessedReadLimit>() == Some(&ProcessedReadLimit::Pages));
	let mut small = ProcessedReadBudget::new(2, 1, charge - 1)?;
	let error = archive
		.read_fenced_processed_page_with_budget(&mut db, &fence, 0, &mut small)
		.await
		.err()
		.context("encoded-byte overflow accepted")?;
	ensure!(error.downcast_ref::<ProcessedReadLimit>() == Some(&ProcessedReadLimit::EncodedBytes));
	ensure!(
		small.usage()
			== ProcessedReadUsage {
				pages: 1,
				artifacts: 0,
				encoded_bytes_upper_bound: 0
			}
	);
	for seq in [0, 3, u64::MAX] {
		ensure!(
			archive
				.read_fenced_processed_record(&mut db, &fence, seq)
				.await
				.is_err()
		);
	}
	ensure!(
		archive
			.read_fenced_processed_page(&mut db, &fence, 3)
			.await
			.is_err()
	);
	archive.append(&mut db, &[record(3)]).await?;
	ensure!(archive.capture_processed_read_fence(&mut db).await? == fence);
	archive.tick_with_records(&mut db).await?;
	let newer = archive.capture_processed_read_fence(&mut db).await?;
	ensure!(newer.processed_through() == 3 && newer.same_authority(&fence));
	// The underlying checked page also verifies the later third row before
	// clipping the result to the old fence: every actual artifact is charged.
	let two_artifacts: i64 =
		sqlx::query_scalar("SELECT sum(bytes)::bigint FROM edda_commander.artifact")
			.fetch_one(&mut db)
			.await?;
	let two_charge = u64::try_from(two_artifacts)? + 2;
	let mut clipped = ProcessedReadBudget::new(2, 2, two_charge)?;
	ensure!(
		archive
			.read_fenced_processed_page_with_budget(&mut db, &fence, 0, &mut clipped)
			.await?
			.records()
			== initial
	);
	ensure!(
		clipped.usage()
			== ProcessedReadUsage {
				pages: 1,
				artifacts: 2,
				encoded_bytes_upper_bound: two_charge
			}
	);
	let error = archive
		.read_fenced_processed_record_with_budget(&mut db, &fence, 2, &mut clipped)
		.await
		.err()
		.context("artifact allowance reset on retry")?;
	ensure!(error.downcast_ref::<ProcessedReadLimit>() == Some(&ProcessedReadLimit::Artifacts));
	ensure!(clipped.usage().pages == 2 && clipped.usage().artifacts == 2);
	ensure!(newer.at_prefix(2)? == fence && newer.at_prefix(0)? == zero);
	ensure!(newer.at_prefix(4).is_err() && fence.at_prefix(3).is_err());
	ensure!(
		archive
			.read_fenced_processed_page(&mut db, &fence, 0)
			.await?
			.records()
			== initial
	);
	ensure!(
		archive
			.read_fenced_processed_record(&mut db, &newer, 3)
			.await?
			.records()
			== [record(3)]
	);
	// Owner-only mutations target this fixture; the reference must be rechecked
	// even after a prior successful read of the same raw artifact.
	let original: serde_json::Value = sqlx::query_scalar(
		"SELECT to_jsonb(r) FROM edda_commander.raw_index r WHERE source_sequence=2",
	)
	.fetch_one(&mut db)
	.await?;
	sqlx::query("UPDATE edda_commander.raw_index SET record_index=255 WHERE source_sequence=2")
		.execute(&mut db)
		.await?;
	ensure!(
		archive
			.read_fenced_processed_record(&mut db, &fence, 2)
			.await
			.is_err()
	);
	sqlx::query("UPDATE edda_commander.raw_index SET record_index=$1 WHERE source_sequence=2")
		.bind(i32::try_from(
			original["record_index"].as_i64().context("slot")?,
		)?)
		.execute(&mut db)
		.await?;
	let artifact: String = sqlx::query_scalar(
		"SELECT artifact_key FROM edda_commander.raw_index WHERE source_sequence=2",
	)
	.fetch_one(&mut db)
	.await?;
	let path = root.join("batches").join(artifact);
	let exact = fs::read(&path)?;
	ensure!(exact.len() <= 2 * 1024 * 1024);
	let mut grown = exact.clone();
	grown.push(b' ');
	fs::write(&path, &grown)?;
	let mut changed = ProcessedReadBudget::new(1, 1, charge)?;
	let error = archive
		.read_fenced_processed_record_with_budget(&mut db, &fence, 2, &mut changed)
		.await
		.err()
		.context("grown artifact accepted")?;
	ensure!(
		error.to_string().contains("bounded regular file"),
		"grown file reached decoding instead of length admission"
	);
	ensure!(
		changed.usage()
			== ProcessedReadUsage {
				pages: 1,
				artifacts: 1,
				encoded_bytes_upper_bound: charge
			}
	);
	fs::write(&path, b"{}")?;
	ensure!(
		archive
			.read_fenced_processed_record(&mut db, &fence, 2)
			.await
			.is_err()
	);
	fs::write(&path, &exact)?;
	ensure!(
		archive
			.read_fenced_processed_record(&mut db, &fence, 2)
			.await?
			.records()
			== &initial[1..]
	);
	sqlx::raw_sql("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
		.execute(&mut db)
		.await?;
	ensure!(archive.capture_processed_read_fence(&mut db).await.is_err());
	sqlx::query("ROLLBACK").execute(&mut db).await?;
	// A changed SQL authority cannot be relabeled as the captured authority.
	sqlx::query("UPDATE edda_commander.api_authority SET authority_id=$1::text::uuid")
		.bind(uuid::Uuid::new_v4().to_string())
		.execute(&mut db)
		.await?;
	ensure!(
		archive
			.read_fenced_processed_page(&mut db, &fence, 0)
			.await
			.is_err()
	);
	sqlx::query("UPDATE edda_commander.api_authority SET authority_id=$1::text::uuid")
		.bind(authority.authority_id.to_string())
		.execute(&mut db)
		.await?;
	archive.close(&mut db).await?;
	// Reusing the same live SQL connection must not preserve an archive-open
	// capability across release/reacquisition of the filesystem/session locks.
	let same_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut db)
		.await?;
	let archive = OnlineArchive::open(&mut db, &root, &authority).await?;
	let reopened = archive.capture_processed_read_fence(&mut db).await?;
	let reopened_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut db)
		.await?;
	ensure!(same_pid == reopened_pid, "reopen proof changed backend");
	let equal_scope = reopened.same_authority(&newer);
	let stale_page = archive
		.read_fenced_processed_page(&mut db, &newer, 0)
		.await
		.is_ok();
	let stale_selected = archive
		.read_fenced_processed_record(&mut db, &newer, 2)
		.await
		.is_ok();
	let stale_empty = archive
		.read_fenced_processed_page(&mut db, &zero, 0)
		.await
		.is_ok();
	ensure!(
		!equal_scope && !stale_page && !stale_selected && !stale_empty,
		"same-session reopen reused retained fences: equality={equal_scope}, page={stale_page}, selected={stale_selected}, empty={stale_empty}"
	);
	ensure!(
		archive
			.read_fenced_processed_record(&mut db, &reopened, 2)
			.await?
			.records()
			== &initial[1..]
	);
	archive.close(&mut db).await?;

	// No new SQL capabilities: these are exactly the existing metadata/read
	// functions plus the existing compatible active-context view needed by open.
	let role = format!("{}_processed_read", database.name());
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {role} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD 'owned-fixture'; GRANT CONNECT ON DATABASE {} TO {role}; GRANT USAGE ON SCHEMA edda_commander TO {role}; GRANT EXECUTE ON FUNCTION edda_commander.ingest_profile(),edda_commander.receipt_status(),edda_commander.raw_page(numeric,integer) TO {role}; GRANT SELECT ON edda_commander.active_context TO {role}",database.name()))).execute(&mut db).await?;
	let mut restricted =
		PgConnection::connect_with(&database.options().username(&role).password("owned-fixture"))
			.await?;
	let archive = OnlineArchive::open(&mut restricted, &root, &authority).await?;
	sqlx::query("SET default_transaction_read_only=on")
		.execute(&mut restricted)
		.await?;
	let readonly = archive
		.capture_processed_read_fence(&mut restricted)
		.await?;
	ensure!(readonly.processed_through() == newer.processed_through());
	ensure!(
		!readonly.same_authority(&newer),
		"new session reused an old ephemeral fence"
	);
	ensure!(
		archive
			.read_fenced_processed_record(&mut restricted, &fence, 2)
			.await
			.is_err()
	);
	ensure!(
		archive
			.read_fenced_processed_record(&mut restricted, &readonly, 2)
			.await?
			.records()
			== &initial[1..]
	);
	let mut readonly_work = ProcessedReadBudget::new(1, 2, two_charge)?;
	ensure!(
		archive
			.read_fenced_processed_record_with_budget(
				&mut restricted,
				&readonly,
				2,
				&mut readonly_work
			)
			.await?
			.records()
			== &initial[1..]
	);
	ensure!(
		readonly_work.usage().artifacts == 2
			&& readonly_work.usage().encoded_bytes_upper_bound == two_charge
	);
	println!(
		"bounded_read_work: first_artifact_charge={charge}, two_artifact_charge={two_charge}, clipped_result_records=2, readonly_selected_records=1"
	);
	// A real SQL wait puts the metadata change between the initial admission
	// and raw-locator retrieval. The established checker must reject the mixture.
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut restricted)
		.await?;
	sqlx::raw_sql("BEGIN; LOCK TABLE edda_commander.raw_index IN ACCESS EXCLUSIVE MODE")
		.execute(&mut db)
		.await?;
	let mutation = async {
		tokio::time::timeout(Duration::from_secs(2), async {
			loop {
				let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM pg_locks WHERE pid=$1 AND relation='edda_commander.raw_index'::regclass AND NOT granted)")
					.bind(pid).fetch_one(&mut db).await?;
				if waiting { break; }
				tokio::time::sleep(Duration::from_millis(5)).await;
			}
			Ok::<_, anyhow::Error>(())
		}).await??;
		sqlx::query("UPDATE edda_commander.api_authority SET authority_id=$1::text::uuid")
			.bind(uuid::Uuid::new_v4().to_string())
			.execute(&mut db)
			.await?;
		sqlx::query("COMMIT").execute(&mut db).await?;
		Ok::<_, anyhow::Error>(())
	};
	let (read, changed) = tokio::join!(
		archive.read_fenced_processed_record(&mut restricted, &readonly, 2),
		mutation,
	);
	changed?;
	let error = read.err().context("authority race was accepted")?;
	ensure!(
		error.to_string().contains("secondary read fence changed"),
		"authority-race proof did not reach metadata recheck: {error}"
	);
	sqlx::query("UPDATE edda_commander.api_authority SET authority_id=$1::text::uuid")
		.bind(authority.authority_id.to_string())
		.execute(&mut db)
		.await?;
	ensure!(
		archive
			.read_fenced_processed_record(&mut restricted, &readonly, 2)
			.await?
			.records()
			== &initial[1..]
	);
	ensure!(
		sqlx::query("SELECT * FROM edda_commander.raw_index")
			.fetch_all(&mut restricted)
			.await
			.is_err()
	);
	archive.close(&mut restricted).await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL bounded historical raw-authority selection proof"]
async fn fenced_processed_reads_preserve_scope_and_reverify_raw() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let root = pg.root().to_path_buf();
	let mut work = Box::pin(proof(&pg));
	let mut tick = tokio::time::interval(Duration::from_millis(20));
	let deadline = tokio::time::sleep(Duration::from_secs(120));
	tokio::pin!(deadline);
	let (mut allocated, mut logical, mut samples) = (0, 0, 0);
	let result = loop {
		tokio::select! {
			r = &mut work => break r,
			() = &mut deadline => break Err(anyhow::anyhow!("owned context proof timeout")),
			_ = tick.tick() => {
				allocated = allocated.max(pg.allocated_footprint_bytes()?);
				logical = logical.max(pg.footprint_bytes()?);
				samples += 1;
				if let Err(e) = pg.assert_storage_bound() { break Err(e); }
			}
		}
	};
	drop(work);
	pg.assert_storage_bound()?;
	pg.stop().await?;
	drop(pg);
	ensure!(!root.exists(), "owned fixture cleanup incomplete");
	println!(
		"{}",
		json!({"allocated_sample_peak":allocated,"logical_sample_peak":logical,"samples":samples,"period_ms":20,"bound_bytes":268_435_456,"runtime_bound_seconds":120,"fixture_records":3,"cleanup_confirmed":true,"limits":"periodic cooperative sampling, not a quota or absolute transient peak; startup not continuously sampled"})
	);
	result
}
