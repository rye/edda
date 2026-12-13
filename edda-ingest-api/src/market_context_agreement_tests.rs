use super::*;
use anyhow::{Result, ensure};
use edda_commander::{self as commander, StoredRecord};
use edda_domain::{CollectorId, CommanderId};
use edda_galaxy_contract::{SystemAddress, World};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path, time::Duration};

#[test]
fn disagreement_or_digest_mismatch_poison_the_whole_consensus() -> Result<()> {
	let key = SystemKey {
		world: World::Live,
		address: SystemAddress::new(u64::MAX),
	};
	let value = candidate::Candidate {
		key,
		snapshot_sha256: "ab".repeat(32),
	};
	ensure!(
		Consensus::default()
			.finish(&value.snapshot_sha256)
			.is_none()
	);
	let mut good = Consensus::default();
	ensure!(good.observe(&value, &value.snapshot_sha256));
	ensure!(good.observe(&value, &value.snapshot_sha256));
	ensure!(
		good.finish(&value.snapshot_sha256)
			== Some(Agreement {
				key,
				snapshot_sha256: value.snapshot_sha256.clone(),
				candidates: 2
			})
	);
	for conflicting in [
		candidate::Candidate {
			key: SystemKey {
				world: World::Legacy,
				..key
			},
			snapshot_sha256: value.snapshot_sha256.clone(),
		},
		candidate::Candidate {
			key: SystemKey {
				address: SystemAddress::new(0),
				..key
			},
			snapshot_sha256: value.snapshot_sha256.clone(),
		},
		candidate::Candidate {
			key,
			snapshot_sha256: "cd".repeat(32),
		},
	] {
		for reverse in [false, true] {
			let mut state = Consensus::default();
			for current in if reverse {
				[&conflicting, &value]
			} else {
				[&value, &conflicting]
			} {
				state.observe(current, &value.snapshot_sha256);
			}
			ensure!(!state.observe(&value, &value.snapshot_sha256));
			ensure!(state.finish(&value.snapshot_sha256).is_none());
		}
	}
	Ok(())
}
#[test]
fn agreement_limits_are_finite_before_any_source_work() -> Result<()> {
	for limits in [
		(0, 1, 1, 1),
		(16385, 1, 1, 1),
		(1, 0, 1, 1),
		(1, 65, 1, 1),
		(1, 1, 0, 1),
		(1, 1, 16385, 1),
		(1, 1, 1, 0),
		(1, 1, 1, 16 * 1024 * 1024 + 1),
	] {
		ensure!(Limits::new(limits.0, limits.1, limits.2, limits.3).is_err());
	}
	ensure!(Limits::new(16384, 64, 16384, 16 * 1024 * 1024).is_ok());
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
fn fixture_snapshot(market: u64) -> Result<CompanionSnapshot> {
	let fixture: Value = serde_json::from_str(include_str!(
		"../tests/fixtures/market-context-candidate.json"
	))?;
	let mut value: CompanionSnapshot = serde_json::from_value(fixture["snapshot"].clone())?;
	let mut raw: Value = serde_json::from_str(&value.content)?;
	raw["MarketID"] = json!(market);
	value.content = serde_json::to_string(&raw)?;
	value.sha256 = format!("{:x}", Sha256::digest(value.content.as_bytes()));
	ensure!(value.valid());
	Ok(value)
}
fn segment(
	start: u64,
	market: u64,
	version: &str,
	address: u64,
	anchored: bool,
	timezone: bool,
) -> Result<Vec<StoredRecord>> {
	let fixture: Value = serde_json::from_str(include_str!(
		"../tests/fixtures/market-context-candidate.json"
	))?;
	let base: Vec<JournalRecord> = serde_json::from_value(fixture["records"].clone())?;
	let mut rows = Vec::new();
	let mut offset = 0;
	for original in base {
		let mut raw: Value = serde_json::from_str(&original.raw_line)?;
		if raw.get("gameversion").is_some() {
			raw["gameversion"] = json!(version);
		}
		if raw.get("MarketID").is_some() {
			raw["MarketID"] = json!(if raw["event"] == "Docked" && !anchored {
				market + 1
			} else {
				market
			});
		}
		if raw.get("SystemAddress").is_some() {
			raw["SystemAddress"] = json!(address);
		}
		if raw["event"] == "Market" && timezone {
			raw["timestamp"] = json!("2026-11-01T20:13:24+01:00");
		}
		let mut record = JournalRecord {
			sequence: start + rows.len() as u64,
			event_id: String::new(),
			file_id: format!("agreement-generated-{start}"),
			byte_offset: offset,
			raw_line: format!("{raw}\r\n"),
		};
		record.event_id = record.expected_event_id();
		offset += record.raw_line.len() as u64;
		rows.push(StoredRecord {
			record,
			received_at_unix: 1_793_561_006,
		});
	}
	ensure!(rows.len() == 5 && serde_json::to_vec(&rows)?.len() < 2 * 1024 * 1024);
	Ok(rows)
}
fn hint(
	snapshot: &CompanionSnapshot,
	rows: &[StoredRecord],
	through: u64,
) -> MarketContextAttachmentV2 {
	let raw: Value = serde_json::from_str(&snapshot.content).unwrap();
	MarketContextAttachmentV2 {
		mapping_revision: 1,
		stream_id: "synthetic-stream".into(),
		snapshot_sha256: snapshot.sha256.clone(),
		market_id: raw["MarketID"].as_u64().unwrap().to_string(),
		original_timestamp: raw["timestamp"].as_str().unwrap().into(),
		captured_through: through,
		fileheader: JournalReference {
			sequence: rows[0].record.sequence,
			event_id: rows[0].record.event_id.clone(),
		},
		market_event: JournalReference {
			sequence: rows[4].record.sequence,
			event_id: rows[4].record.event_id.clone(),
		},
	}
}
fn work() -> Result<ProcessedReadBudget> {
	ProcessedReadBudget::new(64, 256, 1024 * 1024)
}

#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn queued_waits(
	archive: &OnlineArchive,
	db: &mut PgConnection,
	index: &index::ContextIndex<'_>,
	attempt: &Attempt<'_>,
	limits: &Limits,
	database: &IsolatedDatabase,
) -> Result<()> {
	use crate::market_context_work as scheduled;
	use std::sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	};
	// Only this owned fixture disables the short default lock timeout, so the
	// proof observes an actual caller cancellation rather than an ordinary SQL
	// timeout. The owning connection/authority is never replaced or cancelled.
	sqlx::query("SET lock_timeout=0").execute(&mut *db).await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut *db)
		.await?;
	let (client, mut owner) = scheduled::channel::<Decision>(1)?;
	for abort in [false, true] {
		let mut blocker = database.connect().await?;
		sqlx::raw_sql("BEGIN; LOCK TABLE edda_commander.raw_index IN ACCESS EXCLUSIVE MODE")
			.execute(&mut blocker)
			.await?;
		let ticket = client.submit(
			[u8::from(abort); 32],
			if abort {
				Duration::from_secs(10)
			} else {
				Duration::from_millis(250)
			},
		)?;
		let scheduled::Turn::Ready(job) = owner.try_turn() else {
			anyhow::bail!("context job unavailable")
		};
		let observed = Arc::new(AtomicBool::new(false));
		let checked = observed.clone();
		let owner_db = &mut *db;
		let owner_run = job.run(|control| async move {
			let checkpoint = || {
				control.check().map_err(|error| {
					checked.store(true, Ordering::Release);
					anyhow::Error::from(error)
				})
			};
			resolve_controlled(
				archive,
				owner_db,
				index,
				attempt,
				limits,
				&mut work().unwrap(),
				checkpoint,
			)
			.await
			.map_err(|error| {
				error
					.downcast_ref::<scheduled::Failure>()
					.copied()
					.unwrap_or(scheduled::Failure::OwnerUnavailable)
			})
		});
		let caller = async {
			let result=async {
				tokio::time::timeout(Duration::from_secs(1),async {
					loop {
						let waiting:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM pg_locks WHERE pid=$1 AND relation='edda_commander.raw_index'::regclass AND NOT granted)").bind(pid).fetch_one(&mut blocker).await?;
						if waiting {break;}
						tokio::time::sleep(Duration::from_millis(5)).await;
					}
					Ok::<_,anyhow::Error>(())
				}).await??;
				tokio::time::timeout(Duration::from_millis(100),tokio::time::sleep(Duration::from_millis(5))).await?;
				if abort {
					let caller=tokio::spawn(ticket.wait());
					tokio::task::yield_now().await;
					caller.abort();ensure!(caller.await.unwrap_err().is_cancelled());
				} else {
					ensure!(ticket.wait().await==Err(scheduled::Failure::Deadline));
				}
				ensure!(client.available()==0 && client.submit([3;32],Duration::from_secs(10)).err()==Some(scheduled::Failure::Busy),"blocked SQL lost its owner permit");
				Ok::<_,anyhow::Error>(())
			}.await;
			// Release only this fixture's blocker, including on an assertion error.
			sqlx::query("COMMIT").execute(&mut blocker).await?;
			result
		};
		let (report, result) = tokio::join!(owner_run, caller);
		result?;
		ensure!(
			!report.delivered
				&& report.failure
					== Some(if abort {
						scheduled::Failure::Cancelled
					} else {
						scheduled::Failure::Deadline
					})
		);
		ensure!(
			observed.load(Ordering::Acquire),
			"resolver never observed cancellation after its pending read"
		);
		ensure!(client.available() == 1);
		let next = client.submit([4; 32], Duration::from_secs(10))?;
		let scheduled::Turn::Ready(job) = owner.try_turn() else {
			anyhow::bail!("retry job unavailable")
		};
		let owner_db = &mut *db;
		let (report, result) = tokio::join!(
			job.run(|control| async move {
				resolve_controlled(
					archive,
					owner_db,
					index,
					attempt,
					limits,
					&mut work().unwrap(),
					|| control.check().map_err(Into::into),
				)
				.await
				.map_err(|_| scheduled::Failure::OwnerUnavailable)
			}),
			next.wait(),
		);
		ensure!(report.delivered && report.failure.is_none());
		ensure!(matches!(
			result?,
			Decision::Agreed(Agreement { candidates: 2, .. })
		));
		ensure!(client.available() == 1);
	}
	println!(
		"context_owner: timeout and request task abort observed under held raw-index SQL lock; slots held until actual read completion; same owning connection retries agree; no request socket cancellation"
	);
	Ok(())
}
async fn append_index(
	archive: &OnlineArchive,
	db: &mut PgConnection,
	index: &mut index::ContextIndex<'_>,
	rows: &[StoredRecord],
) -> Result<ProcessedReadFence> {
	archive.append(db, rows).await?;
	archive.tick_with_records(db).await?;
	let fence = archive.capture_processed_read_fence(db).await?;
	let page = archive
		.read_fenced_processed_page_with_budget(db, &fence, index.through(), &mut work()?)
		.await?;
	index
		.apply(&page)
		.map_err(|e| anyhow::anyhow!("index {e:?}"))?;
	Ok(fence)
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
		commander_id: CommanderId::new("agreement-fixture")?,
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
	sqlx::query("INSERT INTO edda_commander.role_binding(singleton,version,profile_id,roles) VALUES(true,1,$1::text::uuid,$2)").bind(profile.profile_id.to_string()).bind(serde_json::to_value(commander::CommanderRoles::with_prefix(database.name()))?).execute(&mut db).await?;
	let root = pg.root().join("agreement-raw");
	for path in [&root, &root.join("records"), &root.join("batches")] {
		fs::DirBuilder::new().mode(0o700).create(path)?;
	}
	write(&root.join("store.lock"), b"")?;
	write(
		&root.join("enrollment.json"),
		br#"{"collector_id":"synthetic-collector","stream_id":"synthetic-stream"}"#,
	)?;
	commander::bootstrap_archive(&mut db, &root, 60).await?;
	let generation = commander::new_generation(
		&mut db,
		commander::PARSER_VERSION,
		commander::REDUCER_VERSION,
	)
	.await?;
	commander::replay_generation(&mut db, &root, generation, 60).await?;
	commander::activate_runtime_generation(&mut db, generation, None).await?;
	let authority = commander::prepare_api(&mut db, &root, 60).await?;
	let archive = OnlineArchive::open(&mut db, &root, &authority).await?;
	let scope = archive.capture_processed_read_fence(&mut db).await?;
	let mut index =
		index::ContextIndex::new(&scope, 64, 16384).map_err(|e| anyhow::anyhow!("index {e:?}"))?;
	let limits = Limits::new(64, 64, 64, 16 * 1024)?;
	let snapshot = fixture_snapshot(4_374_738_435)?;
	let original = snapshot.clone();
	let first = segment(1, 4_374_738_435, "4.0.0.1901", 903_847_364_995, true, false)?;
	let one = append_index(&archive, &mut db, &mut index, &first).await?;
	let first_hint = hint(&snapshot, &first, one.processed_through());
	let expected = SystemKey {
		world: World::Live,
		address: SystemAddress::new(903_847_364_995),
	};
	let agreed = resolve(
		&archive,
		&mut db,
		&index,
		&Attempt::bind(&snapshot, &first_hint, &one)?,
		&limits,
		&mut work()?,
	)
	.await?;
	ensure!(
		agreed
			== Decision::Agreed(Agreement {
				key: expected,
				snapshot_sha256: snapshot.sha256.clone(),
				candidates: 1
			})
	);
	let second = segment(6, 4_374_738_435, "4.0.0.1901", 903_847_364_995, true, true)?;
	let both = append_index(&archive, &mut db, &mut index, &second).await?;
	for rows in [&first, &second] {
		let hint = hint(&snapshot, rows, both.processed_through());
		let agreed = resolve(
			&archive,
			&mut db,
			&index,
			&Attempt::bind(&snapshot, &hint, &both)?,
			&limits,
			&mut work()?,
		)
		.await?;
		ensure!(
			agreed
				== Decision::Agreed(Agreement {
					key: expected,
					snapshot_sha256: snapshot.sha256.clone(),
					candidates: 2
				})
		);
	}
	let both_hint = hint(&snapshot, &first, both.processed_through());
	let attempt = Attempt::bind(&snapshot, &both_hint, &both)?;
	for limit in [
		Limits::new(1, 64, 64, 16384)?,
		Limits::new(64, 1, 64, 16384)?,
	] {
		let mut untouched = work()?;
		ensure!(
			resolve(&archive, &mut db, &index, &attempt, &limit, &mut untouched).await?
				== Decision::Deferred(Deferred::Enumeration(index::Incomplete::WorkLimit))
		);
		ensure!(untouched.usage() == edda_commander::ProcessedReadUsage::default());
	}
	let absent = fixture_snapshot(99)?;
	let absent_hint = hint(&absent, &first, both.processed_through());
	ensure!(
		resolve(
			&archive,
			&mut db,
			&index,
			&Attempt::bind(&absent, &absent_hint, &both)?,
			&limits,
			&mut work()?
		)
		.await?
			== Decision::Deferred(Deferred::NoCandidates)
	);
	let mut unknown_time = snapshot.clone();
	let mut content: Value = serde_json::from_str(&unknown_time.content)?;
	content["timestamp"] = json!("invalid");
	unknown_time.content = serde_json::to_string(&content)?;
	unknown_time.sha256 = format!("{:x}", Sha256::digest(unknown_time.content.as_bytes()));
	let unknown_hint = hint(&unknown_time, &first, both.processed_through());
	ensure!(
		resolve(
			&archive,
			&mut db,
			&index,
			&Attempt::bind(&unknown_time, &unknown_hint, &both)?,
			&limits,
			&mut work()?
		)
		.await?
			== Decision::Deferred(Deferred::OriginalInstant)
	);
	let mut exhausted = ProcessedReadBudget::new(64, 2, 1024 * 1024)?;
	ensure!(
		resolve(&archive, &mut db, &index, &attempt, &limits, &mut exhausted).await?
			== Decision::Deferred(Deferred::ReadWork)
	);
	ensure!(exhausted.usage().artifacts == 2 && exhausted.usage().pages == 2);
	ensure!(
		resolve(
			&archive,
			&mut db,
			&index,
			&attempt,
			&Limits::new(64, 64, 4, 16384)?,
			&mut work()?
		)
		.await?
			== Decision::Deferred(Deferred::SegmentLimit)
	);
	ensure!(
		resolve(
			&archive,
			&mut db,
			&index,
			&attempt,
			&Limits::new(64, 64, 64, 1)?,
			&mut work()?
		)
		.await?
			== Decision::Deferred(Deferred::SegmentLimit)
	);
	for (collector, stream, through) in [
		("other", "synthetic-stream", 10),
		("synthetic-collector", "other", 10),
		("synthetic-collector", "synthetic-stream", 9),
	] {
		let mut changed = snapshot.clone();
		changed.collector_id = collector.into();
		let mut hint = both_hint.clone();
		hint.stream_id = stream.into();
		hint.captured_through = through;
		ensure!(Attempt::bind(&changed, &hint, &both).is_err());
		// Metadata refusal must not be replaced by a raw parsing error, even
		// when both are wrong. No borrowed attempt may rebind that source.
		changed.content = "{malformed".into();
		let error = Attempt::bind(&changed, &hint, &both).err().unwrap();
		ensure!(
			error.to_string()
				== if collector != "synthetic-collector" || stream != "synthetic-stream" {
					"companion enrollment differs from server authority"
				} else {
					"original fence differs"
				}
		);
	}
	let mut forged = both_hint.clone();
	forged.fileheader.event_id = "ab".repeat(32);
	ensure!(
		resolve(
			&archive,
			&mut db,
			&index,
			&Attempt::bind(&snapshot, &forged, &both)?,
			&limits,
			&mut work()?
		)
		.await
		.is_err()
	);
	forged = both_hint.clone();
	forged.market_event.event_id = "cd".repeat(32);
	ensure!(
		resolve(
			&archive,
			&mut db,
			&index,
			&Attempt::bind(&snapshot, &forged, &both)?,
			&limits,
			&mut work()?
		)
		.await
		.is_err()
	);
	let mut unsupported = both_hint.clone();
	unsupported.mapping_revision = 2;
	ensure!(
		resolve(
			&archive,
			&mut db,
			&index,
			&Attempt::bind(&snapshot, &unsupported, &both)?,
			&limits,
			&mut work()?
		)
		.await?
			== Decision::Deferred(Deferred::UnsupportedMapping)
	);
	let third = segment(11, 4_374_738_435, "3.8.0.1", 222, true, false)?;
	let conflicting = append_index(&archive, &mut db, &mut index, &third).await?;
	let hint_conflict = hint(&snapshot, &first, conflicting.processed_through());
	ensure!(
		resolve(
			&archive,
			&mut db,
			&index,
			&Attempt::bind(&snapshot, &hint_conflict, &conflicting)?,
			&limits,
			&mut work()?
		)
		.await?
			== Decision::Deferred(Deferred::Disagreement)
	);
	ensure!(matches!(
		resolve(&archive, &mut db, &index, &attempt, &limits, &mut work()?).await?,
		Decision::Agreed(Agreement { candidates: 2, .. })
	));
	let mut uncertain = JournalRecord {
		sequence: 16,
		event_id: String::new(),
		file_id: "uncertain-generated".into(),
		byte_offset: 0,
		raw_line: "{\"event\":\"Market\",\"MarketID\":4374738435,\"timestamp\":\"invalid\"}\n"
			.into(),
	};
	uncertain.event_id = uncertain.expected_event_id();
	let uncertain = append_index(
		&archive,
		&mut db,
		&mut index,
		&[StoredRecord {
			record: uncertain,
			received_at_unix: 1_793_561_006,
		}],
	)
	.await?;
	let hint_uncertain = hint(&snapshot, &first, uncertain.processed_through());
	let mut untouched = work()?;
	ensure!(
		resolve(
			&archive,
			&mut db,
			&index,
			&Attempt::bind(&snapshot, &hint_uncertain, &uncertain)?,
			&limits,
			&mut untouched
		)
		.await?
			== Decision::Deferred(Deferred::Enumeration(index::Incomplete::UncertainMatch))
	);
	ensure!(untouched.usage() == edda_commander::ProcessedReadUsage::default());
	let bad = segment(17, 42, "4.0.0.1901", 903_847_364_995, false, false)?;
	let bad_fence = append_index(&archive, &mut db, &mut index, &bad).await?;
	let bad_snapshot = fixture_snapshot(42)?;
	let bad_hint = hint(&bad_snapshot, &bad, bad_fence.processed_through());
	ensure!(
		resolve(
			&archive,
			&mut db,
			&index,
			&Attempt::bind(&bad_snapshot, &bad_hint, &bad_fence)?,
			&limits,
			&mut work()?
		)
		.await?
			== Decision::Deferred(Deferred::Semantic(candidate::Deferral::NoStationAnchor))
	);
	let future = segment(22, 43, "4.1.0.1", 903_847_364_995, true, false)?;
	let latest = append_index(&archive, &mut db, &mut index, &future).await?;
	let future_snapshot = fixture_snapshot(43)?;
	let future_hint = hint(&future_snapshot, &future, latest.processed_through());
	ensure!(
		resolve(
			&archive,
			&mut db,
			&index,
			&Attempt::bind(&future_snapshot, &future_hint, &latest)?,
			&limits,
			&mut work()?
		)
		.await?
			== Decision::Deferred(Deferred::Semantic(candidate::Deferral::UnknownWorld))
	);
	let before = commander::receipt_status(&mut db).await?;
	let inventory:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_commander.raw_index),(SELECT sum(bytes)::bigint FROM edda_commander.artifact),(SELECT max(bytes) FROM edda_commander.artifact)").fetch_one(&mut db).await?;
	ensure!(
		inventory.0 == 26
			&& inventory.0 <= 64
			&& inventory.1 <= 2 * 1024 * 1024
			&& inventory.2 <= 2 * 1024 * 1024
	);
	let artifact: String = sqlx::query_scalar(
		"SELECT artifact_key FROM edda_commander.raw_index WHERE source_sequence=1",
	)
	.fetch_one(&mut db)
	.await?;
	let path = root.join("batches").join(artifact);
	let exact = fs::read(&path)?;
	ensure!(exact.len() < 2 * 1024 * 1024);
	fs::write(&path, b"{}")?;
	let mut damaged = work()?;
	ensure!(
		resolve(&archive, &mut db, &index, &attempt, &limits, &mut damaged)
			.await
			.is_err()
	);
	ensure!(damaged.usage().artifacts == 1);
	fs::write(&path, &exact)?;
	sqlx::query("SET default_transaction_read_only=on")
		.execute(&mut db)
		.await?;
	queued_waits(&archive, &mut db, &index, &attempt, &limits, &database).await?;
	ensure!(matches!(
		resolve(&archive, &mut db, &index, &attempt, &limits, &mut work()?).await?,
		Decision::Agreed(Agreement { candidates: 2, .. })
	));
	ensure!(commander::receipt_status(&mut db).await? == before && snapshot == original);
	let market: bool =
		sqlx::query_scalar("SELECT EXISTS(SELECT FROM pg_namespace WHERE nspname='edda_market')")
			.fetch_one(&mut db)
			.await?;
	ensure!(!market);
	archive.close(&mut db).await?;
	let reopened = OnlineArchive::open(&mut db, &root, &authority).await?;
	ensure!(
		resolve(&reopened, &mut db, &index, &attempt, &limits, &mut work()?).await?
			== Decision::Deferred(Deferred::Enumeration(index::Incomplete::AuthorityChanged))
	);
	reopened.close(&mut db).await?;
	println!(
		"agreement_proof: 26 generated records; one/two agreeing, competing world/system, matching uncertainty, immutable old fence, enrollment/reference/version/segment/work/integrity refusals, READ ONLY and no market writes"
	);
	Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL ephemeral unanimous companion proof; no normalization"]
async fn all_candidates_share_one_budget_and_original_snapshot() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let root = pg.root().to_path_buf();
	let mut future = Box::pin(proof(&pg));
	let mut tick = tokio::time::interval(Duration::from_millis(20));
	let timeout = tokio::time::sleep(Duration::from_secs(120));
	tokio::pin!(timeout);
	let (mut allocated, mut logical, mut samples) = (0, 0, 0);
	let result = loop {
		tokio::select! {
			result=&mut future=>break result,
			()=&mut timeout=>break Err(anyhow::anyhow!("owned agreement proof timeout")),
			_=tick.tick()=>{allocated=allocated.max(pg.allocated_footprint_bytes()?);logical=logical.max(pg.footprint_bytes()?);samples+=1;if let Err(error)=pg.assert_storage_bound(){break Err(error);}},
		}
	};
	drop(future);
	pg.assert_storage_bound()?;
	pg.stop().await?;
	drop(pg);
	ensure!(!root.exists());
	println!(
		"{}",
		json!({"allocated_sample_peak":allocated,"logical_sample_peak":logical,"samples":samples,"period_ms":20,"bound_bytes":268_435_456,"runtime_bound_seconds":120,"fixture_records":26,"cleanup_confirmed":true,"limits":"periodic sampling after startup, not absolute peak or quota; generated <=64 records and2MiB per artifact; no normalization or real data"})
	);
	result
}

#[test]
fn agreement_fingerprint_matches_pinned_revision() {
	assert_eq!(
		super::fingerprint(),
		"1ca6d6db57d0a48737e460509a45cbb201fb33f1ca71f4b0b4fb217c78814e8f"
	);
}
