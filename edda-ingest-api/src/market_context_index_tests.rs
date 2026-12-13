use super::*;
use anyhow::{Context, Result, ensure};
use edda_commander::{self as commander, OnlineArchive, StoredRecord};
use edda_domain::{CollectorId, CommanderId};
use edda_galaxy_contract::{SystemAddress, World};
use edda_journal_protocol::{CompanionSnapshot, JournalReference, MarketContextAttachmentV2};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{fs, io::Write, path::Path, time::Duration};

fn raw(sequence: u64, file: &str, offset: u64, line: String) -> JournalRecord {
	let mut record = JournalRecord {
		sequence,
		file_id: file.into(),
		byte_offset: offset,
		raw_line: line,
		event_id: String::new(),
	};
	record.event_id = record.expected_event_id();
	record
}
#[test]
fn fixed_key_slots_preserve_unsigned_identity_and_uncertainty_matrix() -> Result<()> {
	let a = LookupKey::new(SystemAddress::new(u64::MAX), "2026-11-01T19:13:24Z")?;
	let b = LookupKey::new(SystemAddress::new(0), "2026-11-01T19:13:24Z")?;
	let c = LookupKey::new(SystemAddress::new(u64::MAX), "2026-11-02T19:13:24Z")?;
	for (line, want) in [
		(
			"{\"event\":\"Market\",\"MarketID\":18446744073709551615,\"timestamp\":\"2026-11-01T20:13:24+01:00\"}\n",
			[true, false, false],
		),
		(
			"{\"event\":\"Market\",\"MarketID\":18446744073709551615,\"timestamp\":\"invalid\"}\n",
			[true, false, true],
		),
		(
			"{\"event\":\"Market\",\"MarketID\":\"00\",\"timestamp\":\"2026-11-01T19:13:24Z\"}\n",
			[true, true, false],
		),
		("{malformed}\n", [true, true, true]),
	] {
		let encoded = slot(&raw(1, "generated", 0, line.into()), None)
			.map_err(|e| anyhow::anyhow!("slot {e:?}"))?
			.context("missing slot")?;
		let found = [&a, &b, &c].map(|key| encoded.pattern.matches(Pattern::exact(key).unwrap()));
		ensure!(found == want);
	}
	Ok(())
}
#[test]
fn context_segment_bounds_and_discontinuities_never_restore_missing_proof() -> Result<()> {
	let first = raw(1, "a", 0, "{}\n".into());
	let next = raw(2, "a", 3, "{}\n".into());
	let mut state = Segment::default();
	assert_eq!(state.advance_bounded(&first, 1, 6), Ok(Some(1)));
	assert_eq!(state.advance_bounded(&next, 1, 6), Ok(None));
	assert_eq!(state.advance(&raw(3, "a", 6, "{}\n".into())), Ok(None));
	assert_eq!(state.advance(&raw(4, "b", 0, "{}\n".into())), Ok(Some(4)));
	assert_eq!(state.advance(&raw(5, "a", 9, "{}\n".into())), Ok(None));
	assert_eq!(state.advance(&raw(6, "a", 12, "{}\n".into())), Ok(None));
	assert_eq!(state.advance_bounded(&first, 2, 3), Ok(Some(1)));
	assert_eq!(state.advance_bounded(&next, 2, 3), Ok(None));
	assert_eq!(
		state.advance(&raw(7, "a", u64::MAX, "{}\n".into())),
		Err(Incomplete::MalformedPage)
	);
	ensure!(fingerprint().len() == 64);
	Ok(())
}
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
fn source() -> Result<(CompanionSnapshot, Vec<StoredRecord>)> {
	let fixture: Value = serde_json::from_str(include_str!(
		"../tests/fixtures/market-context-candidate.json"
	))?;
	let snapshot: CompanionSnapshot = serde_json::from_value(fixture["snapshot"].clone())?;
	let base: Vec<JournalRecord> = serde_json::from_value(fixture["records"].clone())?;
	let mut rows = Vec::new();
	for (file, version, system) in [
		("a", "4.0.0.1901", 903_847_364_995_u64),
		("b", "3.8.0.1", 222),
	] {
		let mut offset = 0;
		for original in &base {
			let mut v: Value = serde_json::from_str(&original.raw_line)?;
			if v.get("gameversion").is_some() {
				v["gameversion"] = json!(version);
			}
			if v.get("SystemAddress").is_some() {
				v["SystemAddress"] = json!(system);
			}
			if file == "b" && v["event"] == "Market" {
				v["timestamp"] = json!("2026-11-01T20:13:24+01:00");
			}
			let line = format!("{v}\r\n");
			let record = raw(rows.len() as u64 + 1, file, offset, line);
			offset += record.raw_line.len() as u64;
			rows.push(StoredRecord {
				record,
				received_at_unix: snapshot.captured_at_unix + 1,
			});
		}
	}
	let mut offset = 4096;
	for line in [
		format!(
			"{}\n",
			json!({"event":"Market","MarketID":9,"timestamp":"2026-11-01T19:13:24Z"})
		),
		format!(
			"{}\n",
			json!({"event":"Market","MarketID":4_374_738_435_u64,"timestamp":"invalid"})
		),
		format!(
			"{}\n",
			json!({"event":"FutureUnknownEvent","timestamp":"2026-11-01T19:13:24Z"})
		),
		"{malformed}\n".into(),
	] {
		let record = raw(rows.len() as u64 + 1, "c", offset, line);
		offset += record.raw_line.len() as u64;
		rows.push(StoredRecord {
			record,
			received_at_unix: snapshot.captured_at_unix + 1,
		});
	}
	ensure!(rows.len() <= 64 && serde_json::to_vec(&rows)?.len() <= 2 * 1024 * 1024);
	Ok((snapshot, rows))
}
async fn append(
	archive: &OnlineArchive,
	db: &mut PgConnection,
	rows: &[StoredRecord],
) -> Result<()> {
	ensure!(rows.len() <= 64 && serde_json::to_vec(rows)?.len() <= 2 * 1024 * 1024);
	archive.append(db, rows).await?;
	archive.tick_with_records(db).await?;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn proof(pg: &IsolatedPostgres) -> Result<()> {
	use std::os::unix::fs::DirBuilderExt;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql("SET log_min_messages='panic'; SET log_min_error_statement='panic'; SET log_error_verbosity='terse'").execute(&mut db).await?;
	commander::migrate(&mut db).await?;
	let profile = commander::CommanderProfile {
		profile_id: uuid::Uuid::new_v4(),
		commander_id: CommanderId::new("context-index-fixture")?,
		collector_id: CollectorId::new("synthetic-collector")?,
		stream_id: "synthetic-stream".into(),
		max_history_records: 64,
		max_raw_bytes: 2 * 1024 * 1024,
		max_archive_bytes: 2 * 1024 * 1024,
		max_artifacts: 64,
		checkpoint: commander::CheckpointBounds {
			max_bytes: 1024 * 1024,
			max_material_items_per_category: 512,
			max_material_name_bytes: 128,
			max_exploration_systems: 128,
			max_exploration_bodies_per_system: 128,
			max_warning_codes: 64,
		},
	};
	commander::configure_profile(&mut db, &profile).await?;
	sqlx::query("INSERT INTO edda_commander.role_binding(singleton,version,profile_id,roles) VALUES(true,1,$1::text::uuid,$2)")
		.bind(profile.profile_id.to_string()).bind(serde_json::to_value(commander::CommanderRoles::with_prefix(database.name()))?)
		.execute(&mut db).await?;
	let root = pg.root().join("index-raw");
	for p in [&root, &root.join("records"), &root.join("batches")] {
		fs::DirBuilder::new().mode(0o700).create(p)?;
	}
	write(&root.join("store.lock"), b"")?;
	write(
		&root.join("enrollment.json"),
		br#"{"collector_id":"synthetic-collector","stream_id":"synthetic-stream"}"#,
	)?;
	commander::bootstrap_archive(&mut db, &root, 60).await?;
	let generation = commander::new_generation(&mut db, 1, 1).await?;
	commander::replay_generation(&mut db, &root, generation, 60).await?;
	commander::activate_runtime_generation(&mut db, generation, None).await?;
	let authority = commander::prepare_api(&mut db, &root, 60).await?;
	let archive = OnlineArchive::open(&mut db, &root, &authority).await?;
	let scope = archive.capture_processed_read_fence(&mut db).await?;
	let (snapshot, rows) = source()?;
	let key = LookupKey::new(SystemAddress::new(4_374_738_435), "2026-11-01T19:13:24Z")?;
	let other = LookupKey::new(SystemAddress::new(2), "2026-11-01T19:13:24Z")?;
	let later = LookupKey::new(SystemAddress::new(2), "2026-11-02T19:13:24Z")?;
	let same_market_later =
		LookupKey::new(SystemAddress::new(4_374_738_435), "2026-11-02T19:13:24Z")?;
	let mut index =
		ContextIndex::new(&scope, 16, 8192).map_err(|e| anyhow::anyhow!("new: {e:?}"))?;
	let bytes = index.logical_retained_bytes();
	ensure!(ContextIndex::new(&scope, 16, bytes).is_ok());
	ensure!(ContextIndex::new(&scope, 16, bytes - 1).is_err());
	ensure!(ContextIndex::new(&scope, MAX_ENTRIES + 1, 8192).is_err());
	ensure!(
		ContextIndex::new(
			&scope,
			16,
			usize::try_from(MARKET_BUDGET_BYTES).unwrap() + 1
		)
		.is_err()
	);
	append(&archive, &mut db, &rows[..5]).await?;
	let first = archive.capture_processed_read_fence(&mut db).await?;
	assert!(matches!(
		index.select(&archive, &mut db, &first, &key, 16, 16).await,
		Err(Incomplete::Building)
	));
	let page = archive
		.read_fenced_processed_page(&mut db, &first, 0)
		.await?;
	ensure!(index.apply(&page).is_ok() && index.through() == 5);
	ensure!(index.apply(&page) == Err(Incomplete::PageOrder) && index.through() == 5);
	assert!(matches!(
		index.select(&archive, &mut db, &first, &key, 0, 16).await,
		Err(Incomplete::WorkLimit)
	));
	assert!(matches!(
		index.select(&archive, &mut db, &first, &key, 16, 0).await,
		Err(Incomplete::WorkLimit)
	));
	let selected = index
		.select(&archive, &mut db, &first, &key, 16, 16)
		.await
		.map_err(|e| anyhow::anyhow!("select {e:?}"))?
		.candidates()
		.collect::<Vec<_>>();
	ensure!(selected.iter().map(|s| s.sequence).collect::<Vec<_>>() == [5]);
	append(&archive, &mut db, &rows[5..10]).await?;
	let both = archive.capture_processed_read_fence(&mut db).await?;
	// Delayed proof attempts arrive after the server already processed more.
	// Narrowing the server-checked extent reproduces the immutable old fence.
	let historical = both.at_prefix(5)?;
	ensure!(historical == first && both.at_prefix(11).is_err());
	let next = archive
		.read_fenced_processed_page(&mut db, &both, 5)
		.await?;
	let mut capacity =
		ContextIndex::new(&scope, 1, 8192).map_err(|e| anyhow::anyhow!("cap {e:?}"))?;
	ensure!(capacity.apply(&page).is_ok());
	ensure!(capacity.apply(&next) == Err(Incomplete::Capacity) && capacity.through() == 5);
	assert!(matches!(
		capacity
			.select(&archive, &mut db, &first, &key, 16, 16)
			.await,
		Err(Incomplete::Capacity)
	));
	ensure!(index.apply(&next).is_ok());
	ensure!(
		index
			.select(&archive, &mut db, &historical, &key, 16, 16)
			.await
			.map_err(|e| anyhow::anyhow!("historical {e:?}"))?
			.candidates()
			.count()
			== 1
	);
	let mut replay =
		ContextIndex::new(&scope, 16, 8192).map_err(|e| anyhow::anyhow!("replay {e:?}"))?;
	ensure!(replay.apply(&next) == Err(Incomplete::PageOrder) && replay.through() == 0);
	ensure!(
		replay
			.apply(
				&archive
					.read_fenced_processed_page(&mut db, &both, 0)
					.await?
			)
			.is_ok()
	);
	let enumeration = index
		.select(&archive, &mut db, &both, &key, 16, 16)
		.await
		.map_err(|e| anyhow::anyhow!("both {e:?}"))?;
	ensure!(enumeration.fence() == &both);
	let selected = enumeration.candidates().collect::<Vec<_>>();
	ensure!(
		selected
			.iter()
			.map(|s| (s.sequence, s.segment_start))
			.collect::<Vec<_>>()
			== [(5, 1), (10, 6)]
	);
	ensure!(
		selected
			== replay
				.select(&archive, &mut db, &both, &key, 16, 16)
				.await
				.map_err(|e| anyhow::anyhow!("replayed {e:?}"))?
				.candidates()
				.collect::<Vec<_>>()
	);
	assert!(matches!(
		index.select(&archive, &mut db, &both, &key, 16, 1).await,
		Err(Incomplete::WorkLimit)
	));
	ensure!(
		index
			.select(&archive, &mut db, &first, &key, 16, 16)
			.await
			.map_err(|e| anyhow::anyhow!("old {e:?}"))?
			.candidates()
			.count()
			== 1
	);
	// Both matching worlds/systems are exposed. Fresh full segments feed R30;
	// favorable attachment selection cannot make them one agreeing context.
	let mut outcomes = Vec::new();
	for reference in selected {
		let raw = archive
			.read_fenced_processed_record(&mut db, &both, reference.sequence)
			.await?;
		ensure!(
			event_id(&raw.records()[0].record).map_err(|e| anyhow::anyhow!("id {e:?}"))?
				== reference.event_id
		);
		let segment = archive
			.read_fenced_processed_page(&mut db, &both, reference.segment_start - 1)
			.await?;
		let records: Vec<_> = segment
			.records()
			.iter()
			.take_while(|r| r.record.sequence <= reference.sequence)
			.map(|r| r.record.clone())
			.collect();
		let attachment = MarketContextAttachmentV2 {
			mapping_revision: 1,
			stream_id: "synthetic-stream".into(),
			snapshot_sha256: snapshot.sha256.clone(),
			market_id: "4374738435".into(),
			original_timestamp: "2026-11-01T19:13:24Z".into(),
			captured_through: both.processed_through(),
			fileheader: JournalReference {
				sequence: records[0].sequence,
				event_id: records[0].event_id.clone(),
			},
			market_event: JournalReference {
				sequence: reference.sequence,
				event_id: raw.records()[0].record.event_id.clone(),
			},
		};
		let super::super::market_context_candidate::Verdict::Candidate(candidate) =
			super::super::market_context_candidate::evaluate(&snapshot, &attachment, &records)?
		else {
			anyhow::bail!("synthetic full segment deferred");
		};
		outcomes.push((candidate.key.world, candidate.key.address.get()));
	}
	ensure!(outcomes == [(World::Live, 903_847_364_995), (World::Legacy, 222)]);
	for (end, want_other, want_later) in [
		(11, None, None),
		(12, None, None),
		(13, Some(Incomplete::UncertainMatch), None),
		(
			14,
			Some(Incomplete::UncertainMatch),
			Some(Incomplete::UncertainMatch),
		),
	] {
		let start = usize::try_from(index.through()).unwrap();
		append(&archive, &mut db, &rows[start..end]).await?;
		let fence = archive.capture_processed_read_fence(&mut db).await?;
		ensure!(
			index
				.apply(
					&archive
						.read_fenced_processed_page(&mut db, &fence, start as u64)
						.await?
				)
				.is_ok()
		);
		for (q, want) in [(&other, want_other), (&later, want_later)] {
			match (
				index.select(&archive, &mut db, &fence, q, 16, 16).await,
				want,
			) {
				(Ok(e), None) => ensure!(e.candidates().count() == 0),
				(Err(found), Some(want)) => ensure!(found == want),
				_ => anyhow::bail!("uncertainty disappeared at {end}"),
			}
		}
		if end == 11 {
			let missing = LookupKey::new(SystemAddress::new(9), "2026-11-01T19:13:24Z")?;
			assert!(matches!(
				index
					.select(&archive, &mut db, &fence, &missing, 16, 16)
					.await,
				Err(Incomplete::SegmentUnavailable)
			));
		}
		if end >= 12 {
			assert!(matches!(
				index.select(&archive, &mut db, &fence, &key, 16, 16).await,
				Err(Incomplete::UncertainMatch)
			));
			assert!(matches!(
				index
					.select(&archive, &mut db, &fence, &same_market_later, 16, 16)
					.await,
				Err(Incomplete::UncertainMatch)
			));
		}
		// Later uncertainty cannot contaminate a previously frozen attempt.
		ensure!(
			index
				.select(&archive, &mut db, &both, &key, 16, 16)
				.await
				.map_err(|e| anyhow::anyhow!("frozen {e:?}"))?
				.candidates()
				.count()
				== 2
		);
	}
	ensure!(index.logical_retained_bytes() == bytes);
	archive.close(&mut db).await?;
	let archive = OnlineArchive::open(&mut db, &root, &authority).await?;
	let fresh = archive.capture_processed_read_fence(&mut db).await?;
	let new_page = archive
		.read_fenced_processed_page(&mut db, &fresh, 0)
		.await?;
	assert!(matches!(
		index.select(&archive, &mut db, &both, &key, 16, 16).await,
		Err(Incomplete::AuthorityChanged)
	));
	ensure!(index.apply(&new_page) == Err(Incomplete::AuthorityChanged) && index.through() == 14);
	assert!(matches!(
		index.select(&archive, &mut db, &both, &key, 16, 16).await,
		Err(Incomplete::AuthorityChanged)
	));
	let mut rebuilt =
		ContextIndex::new(&fresh, 16, 8192).map_err(|e| anyhow::anyhow!("rebuild {e:?}"))?;
	assert!(matches!(
		rebuilt
			.select(&archive, &mut db, &fresh, &key, 16, 16)
			.await,
		Err(Incomplete::Building)
	));
	ensure!(rebuilt.apply(&new_page).is_ok());
	assert!(matches!(
		rebuilt
			.select(&archive, &mut db, &fresh, &key, 16, 16)
			.await,
		Err(Incomplete::UncertainMatch)
	));
	archive.close(&mut db).await?;
	let no_market_schema: bool =
		sqlx::query_scalar("SELECT to_regnamespace('edda_market') IS NULL")
			.fetch_one(&mut db)
			.await?;
	ensure!(no_market_schema);
	Ok(())
}
#[tokio::test]
#[ignore = "explicit owned PostgreSQL checked-page to private context-index composition"]
async fn checked_pages_enumerate_all_candidates_and_uncertainty_atomically() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let root = pg.root().to_path_buf();
	let mut work = Box::pin(proof(&pg));
	let mut interval = tokio::time::interval(Duration::from_millis(20));
	let deadline = tokio::time::sleep(Duration::from_secs(120));
	tokio::pin!(deadline);
	let (mut allocated, mut logical, mut samples) = (0, 0, 0);
	let result = loop {
		tokio::select! {
			r=&mut work => break r,
			()=&mut deadline => break Err(anyhow::anyhow!("owned index proof timeout")),
			_=interval.tick() => {
				allocated=allocated.max(pg.allocated_footprint_bytes()?);logical=logical.max(pg.footprint_bytes()?);samples+=1;
				if let Err(e)=pg.assert_storage_bound(){break Err(e);}
			}
		}
	};
	drop(work);
	pg.assert_storage_bound()?;
	pg.stop().await?;
	drop(pg);
	ensure!(!root.exists());
	println!(
		"{}",
		json!({"records":14,"allocated_sample_peak":allocated,"logical_sample_peak":logical,"samples":samples,"period_ms":20,"cap_bytes":268_435_456,"deadline_seconds":120,"cleanup_confirmed":true,"limits":"periodic cooperative checks, not quota/absolute peak; startup not continuously sampled; no production reservation/normalization"})
	);
	result
}

#[path = "market_context_index_storage_tests.rs"]
mod store_modes;

#[test]
fn index_fingerprint_matches_pinned_revision() {
	assert_eq!(
		super::fingerprint(),
		"71afbbd09f5037f31284891969662b010e1dd940de5eba02eba597fe1e60f168"
	);
}
