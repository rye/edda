use super::*;
use crate::parser;
use chrono::{SecondsFormat, TimeDelta, Utc};
use edda_test_support::IsolatedPostgres;
use sha2::{Digest, Sha256};
use std::{
	collections::{BTreeMap, BTreeSet},
	io::Write,
	time::Duration,
};
#[allow(dead_code)]
#[path = "../tests/tiered_measurement/footprint.rs"]
mod footprint;
use super::source::preflight_reuse as preflight;

fn records() -> Vec<Value> {
	let now = (Utc::now() - TimeDelta::minutes(1)).to_rfc3339_opts(SecondsFormat::Nanos, true);
	let make = |id: u64| json!({"id64":id,"name":"Synthetic","coords":{"x":0,"y":0,"z":0},"date":now,"bodies":[]});
	let mut first = make(u64::MAX);
	first["population"] = json!(1);
	first["stations"] = json!([{"id":100,"name":"Synthetic","market":{"updateTime":now,"commodities":[{"name":"gold","supply":5}]}}]);
	let mut outside = make(0);
	outside["coords"]["x"] = json!(200_000);
	outside["bodies"] = json!("must never canonicalize outside");
	let mut repeated = make(u64::MAX);
	repeated["population"] = json!(2);
	repeated["date"] = json!(Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true));
	let mut failed = make(8);
	failed["name"] = Value::Null;
	let mut bad_detail = make(8);
	bad_detail["bodies"] = json!([{"bodyId":"bad"}]);
	let mut unlocated = make(9);
	unlocated["coords"] = Value::Null;
	vec![
		first,
		outside,
		repeated,
		failed,
		bad_detail,
		make(8),
		unlocated,
		make(9),
	]
}
fn fixture(records: &[Value]) -> Result<(tempfile::TempDir, Config)> {
	ensure!(records.len() <= 64, "synthetic fixture record cap");
	let root = tempfile::tempdir()?;
	let source = root.path().join("synthetic.gz");
	let report = root.path().join("preflight.json");
	let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
	let raw_bytes = serde_json::to_vec(records)?;
	ensure!(
		raw_bytes.len() <= 2 * 1024 * 1024,
		"synthetic decoded/index input bound"
	);
	encoder.write_all(&raw_bytes)?;
	let compressed = encoder.finish()?;
	ensure!(
		compressed.len() <= 2 * 1024 * 1024,
		"synthetic gzip fixture cap"
	);
	std::fs::write(&source, &compressed)?;
	preflight::run(&preflight::Args {
		source: source.clone(),
		expected_length: compressed.len() as u64,
		expected_sha256: format!("{:x}", Sha256::digest(&compressed)),
		report: report.clone(),
		report_bound: 65536,
		record_bound: 2 * 1024 * 1024,
		sample_policy: preflight::SamplePolicy::None,
		max_samples: 0,
		sample_byte_bound: 0,
		index_max_samples: 0,
		index_sample_byte_bound: 0,
		progress_seconds: 30,
		progress_records: 1_000_000,
	})?;
	let checkpoints = root.path().join("checkpoints");
	std::fs::create_dir(&checkpoints)?;
	let config = Config {
		source,
		report,
		checkpoint_dir: checkpoints,
		ledger: root.path().join("ledger.json"),
		database_url: String::new(),
		world: World::Live,
		batch_records: 3,
		batch_bytes: 8 * 1024 * 1024,
		replace_scratch_lease: false,
	};
	Ok((root, config))
}
fn ledger(pg: &IsolatedPostgres, config: &Config) -> Result<()> {
	let now = Utc::now();
	// Explicit synthetic-only fixture charges. No production zero-cost fallback.
	let charges = markets::VerifiedCharges {
		measured_at: (now - TimeDelta::seconds(1)).to_rfc3339_opts(SecondsFormat::Nanos, true),
		valid_until: (now + TimeDelta::seconds(59)).to_rfc3339_opts(SecondsFormat::Nanos, true),
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(20 * 1024 * 1024 * 1024 + pg.allocated_footprint_bytes()?),
		free_bytes: Some(fs2::available_space(pg.root())?),
	};
	std::fs::write(&config.ledger, serde_json::to_vec(&charges)?)?;
	Ok(())
}
#[test]
fn preflight_and_file_checkpoint_refuse_incompatible_or_ahead_inputs() -> Result<()> {
	let (_root, config) = fixture(&records())?;
	let report = Preflight::load(&config.report)?;
	let b = binding(&config, &report)?;
	let files = checkpoint::Files::open(&config.checkpoint_dir)?;
	let mut progress = ip::RunProgress::default();
	let outcome = ip::RecordOutcome {
		ordinal: 1,
		address: Some(SystemAddress::new(1)),
		raw_record_sha256: "a".repeat(64),
		classification: ip::Classification::Selected,
		index_reason: None,
		detail_reason: None,
	};
	progress.accounting = ip::advance(&Accounting::default(), None, &outcome)?.0;
	files.publish(&b, &progress)?;
	ensure!(
		files.validate(&b, &ip::RunProgress::default()).is_err(),
		"ahead file accepted"
	);
	let mut terminal = progress.clone();
	terminal.accounting.parser_eof = true;
	terminal.accounting.decompressor_eof = true;
	files.validate(&b, &terminal)?;
	let mut ahead = progress.clone();
	ahead.markets.applied = 99;
	files.publish(&b, &ahead)?;
	ensure!(
		files.validate(&b, &terminal).is_err(),
		"ahead market counters accepted"
	);
	files.publish(&b, &progress)?;
	let mut other = b.clone();
	other.artifact_bytes += 1;
	ensure!(
		files.validate(&other, &progress).is_err(),
		"mismatched binding accepted"
	);
	let base = source::bounded_json(&config.report, 16 * 1024 * 1024)?;
	for field in [
		"contract_fingerprint",
		"classifier",
		"parser",
		"transformation",
		"compressed_sha256_of_read_bytes",
	] {
		let mut bad = base.clone();
		bad[field] = json!("mismatch");
		std::fs::write(&config.report, serde_json::to_vec(&bad)?)?;
		ensure!(
			Preflight::load(&config.report).is_err(),
			"incompatible report aggregate accepted"
		);
	}
	std::fs::write(&config.report, serde_json::to_vec(&base)?)?;
	let mut v = base;
	v["parser_eof"] = json!(false);
	std::fs::write(&config.report, serde_json::to_vec(&v)?)?;
	ensure!(
		Preflight::load(&config.report).is_err(),
		"partial preflight accepted"
	);
	Ok(())
}

async fn fresh_db(
	pg: &IsolatedPostgres,
) -> Result<(edda_test_support::IsolatedDatabase, PgConnection)> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	sqlx::raw_sql("SET log_min_messages='panic'; SET log_min_error_statement='panic'; SET log_error_verbosity='terse'").execute(&mut db).await?;
	tiered::migrate_tiered(&mut db).await?;
	Ok((database, db))
}
async fn stored(db: &mut PgConnection) -> Result<ip::RunProgress> {
	Ok(serde_json::from_value(
		sqlx::query_scalar("SELECT progress FROM edda_galaxy_v1.import_run")
			.fetch_one(db)
			.await?,
	)?)
}
async fn canonical_counts(db: &mut PgConnection) -> Result<(i64, i64, i64)> {
	Ok(sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy_v1.system_index),(SELECT count(*) FROM edda_galaxy_v1.membership),(SELECT count(*) FROM edda_market.observation)").fetch_one(db).await?)
}
fn expected() -> Result<Accounting> {
	let fixture: Value = serde_json::from_str(include_str!(
		"../../edda-galaxy-contract/tests/fixtures/import-recovery.json"
	))?;
	Ok(serde_json::from_value(fixture["before_eof"].clone())?)
}
async fn verify_final(db: &mut PgConnection, receipt: &Receipt, raw: &[Value]) -> Result<()> {
	let mut counters = expected()?;
	counters.parser_eof = true;
	counters.decompressor_eof = true;
	ensure!(
		receipt.progress.accounting == counters && receipt.source_integrity_verified,
		"shared eight-record counters differ"
	);
	ensure!(
		receipt.progress.markets.applied == 1,
		"market replay lost/doubled observations"
	);
	ensure!(
		canonical_counts(db).await? == (4, 3, 1),
		"canonical/market cardinalities differ"
	);
	ensure!(
		!receipt.progress.accounting.completed()?,
		"source refusals falsely complete"
	);
	let key = SystemKey {
		world: World::Live,
		address: SystemAddress::new(u64::MAX),
	};
	let read = tiered::read(db, key)
		.await?
		.context("retained source absent")?;
	ensure!(
		read.index_coverage.status == CoverageStatus::Partial
			&& read.detail_coverage.status == CoverageStatus::Partial
			&& read.index_coverage.committed_records == counters.index_committed_records
			&& read.index_coverage.unique_systems == Some(counters.unique_index_systems)
			&& read.detail_coverage.committed_records == counters.details_committed_records
			&& read.detail_coverage.unique_systems == Some(counters.unique_detail_systems),
		"refused source records lost partial query coverage"
	);
	let details = read.details.context("selected details absent")?;
	ensure!(
		details.metadata.population.as_ref().unwrap().value == 2,
		"later conflicting population not retained"
	);
	let fact = details.metadata.population.as_ref().unwrap();
	let raw_bytes = serde_json::to_vec(&raw[2])?;
	ensure!(
		fact.support.iter().all(
			|s| s.record_digest_scope == RecordDigestScope::RawRecordBytes
				&& s.record_sha256 == format!("{:x}", Sha256::digest(&raw_bytes))
		),
		"source-to-first-read raw provenance mismatch"
	);
	let outside = tiered::read(
		db,
		SystemKey {
			world: World::Live,
			address: SystemAddress::new(0),
		},
	)
	.await?
	.unwrap();
	ensure!(
		outside.details.is_none(),
		"outside record was canonicalized/retained"
	);
	Ok(())
}
#[tokio::test]
#[ignore = "explicit generated gzip/owned PostgreSQL resume proof; <=2 MiB/64 records, 256 MiB/240 seconds"]
async fn source_engine_resume_and_witness_gate() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240), resume_proof()).await??;
	Ok(())
}
async fn resume_proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let monitor = footprint::Monitor::start(pg.root().into(), pg.data_dir().join("pg_wal"));
	let result = tokio::select! {r=resume_body(&pg,&monitor)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("owned fixture allocation bound"))};
	drop(monitor);
	pg.stop().await?;
	result
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn resume_body(pg: &IsolatedPostgres, monitor: &footprint::Monitor) -> Result<()> {
	let raw = records();
	for split in [0u64, 1, 3, 4, 5, 7, 8] {
		let (_database, mut db) = fresh_db(pg).await?;
		let (_root, config) = fixture(&raw)?;
		ledger(pg, &config)?;
		let partial = execute(
			&mut db,
			&config,
			Cancel::default(),
			&Hooks {
				stop_after: Some(split),
				..Default::default()
			},
		)
		.await?;
		ensure!(
			partial.progress.accounting.scanned_records == split
				&& !partial.source_integrity_verified,
			"controlled interruption boundary mismatch"
		);
		let before_markets = partial.progress.markets.clone();
		// Simulate crash loss of only the explicitly rebuildable scratch.
		sqlx::raw_sql("TRUNCATE edda_galaxy_v1.import_seen,edda_galaxy_v1.import_seen_lease")
			.execute(&mut db)
			.await?;
		let done = execute(&mut db, &config, Cancel::default(), &Hooks::default()).await?;
		verify_final(&mut db, &done, &raw).await?;
		ensure!(
			before_markets.applied <= done.progress.markets.applied,
			"market counters regressed"
		);
		let terminal = execute(&mut db, &config, Cancel::default(), &Hooks::default()).await?;
		ensure!(
			terminal.already_terminal && terminal.progress == done.progress,
			"EOF run appended"
		);
		monitor.check()?;
		pg.assert_storage_bound()?;
	}
	// Missing, extra and changed witnesses must refuse before any new writes.
	let (_database, mut db) = fresh_db(pg).await?;
	let (_root, config) = fixture(&raw)?;
	ledger(pg, &config)?;
	let partial = execute(
		&mut db,
		&config,
		Cancel::default(),
		&Hooks {
			stop_after: Some(5),
			..Default::default()
		},
	)
	.await?;
	let original = canonical_counts(&mut db).await?;
	let stored_binding: Value = sqlx::query_scalar("SELECT binding FROM edda_galaxy_v1.import_run")
		.fetch_one(&mut db)
		.await?;
	let mut changed = stored_binding.clone();
	changed["parser_sha256"] = json!("0".repeat(64));
	sqlx::query("UPDATE edda_galaxy_v1.import_run SET binding=$1")
		.bind(changed)
		.execute(&mut db)
		.await?;
	ensure!(
		execute(&mut db, &config, Cancel::default(), &Hooks::default())
			.await
			.is_err(),
		"changed implementation binding resumed"
	);
	sqlx::query("UPDATE edda_galaxy_v1.import_run SET binding=$1")
		.bind(stored_binding)
		.execute(&mut db)
		.await?;
	sqlx::query(
		"UPDATE edda_galaxy_v1.import_seen_lease SET binding_hash=decode(repeat('00',32),'hex')",
	)
	.execute(&mut db)
	.await?;
	ensure!(
		execute(&mut db, &config, Cancel::default(), &Hooks::default())
			.await
			.is_err(),
		"conflicting scratch lease replaced silently"
	);
	sqlx::query("UPDATE edda_galaxy_v1.import_seen_lease SET binding_hash=(SELECT binding_hash FROM edda_galaxy_v1.import_run)").execute(&mut db).await?;
	ensure!(
		canonical_counts(&mut db).await? == original,
		"refused resume changed canonical data"
	);

	for change in 0..3 {
		let mut tx = db.begin().await?;
		if change == 0 {
			sqlx::query("DELETE FROM edda_galaxy_v1.import_deferred WHERE ordinal=4")
				.execute(&mut *tx)
				.await?;
		} else if change == 1 {
			sqlx::query("INSERT INTO edda_galaxy_v1.import_deferred SELECT binding_hash,99,'8',decode(repeat('ab',32),'hex'),'directory_rejected','index_dependency' FROM edda_galaxy_v1.import_run").execute(&mut *tx).await?;
		} else {
			sqlx::query("UPDATE edda_galaxy_v1.import_deferred SET raw_record_sha256=decode(repeat('00',32),'hex') WHERE ordinal=4").execute(&mut *tx).await?;
		}
		tx.commit().await?;
		ensure!(
			execute(&mut db, &config, Cancel::default(), &Hooks::default())
				.await
				.is_err(),
			"tampered witness accepted"
		);
		ensure!(
			canonical_counts(&mut db).await? == original
				&& stored(&mut db).await? == partial.progress,
			"recovery gate performed canonical replay"
		);
		if change == 0 {
			let report = Preflight::load(&config.report)?;
			let b = binding(&config, &report)?;
			let hash = semantic_hash(&b)?;
			let meta = parser::RecordMetadata {
				ordinal: 4,
				original_object_bytes: serde_json::to_vec(&raw[3])?.len() as u64,
				original_object_sha256: format!(
					"{:x}",
					Sha256::digest(serde_json::to_vec(&raw[3])?)
				),
			};
			let outcome = prepare(
				&SourceRecord {
					meta,
					raw: raw[3].clone(),
				},
				&config,
				&report,
			)?
			.outcome;
			sqlx::query("INSERT INTO edda_galaxy_v1.import_deferred VALUES(decode($1,'hex'),4,'8',decode($2,'hex'),'directory_rejected','index_dependency')").bind(hash).bind(outcome.raw_record_sha256).execute(&mut db).await?;
		} else if change == 1 {
			sqlx::query("DELETE FROM edda_galaxy_v1.import_deferred WHERE ordinal=99")
				.execute(&mut db)
				.await?;
		} else {
			sqlx::query(
				"UPDATE edda_galaxy_v1.import_deferred SET raw_record_sha256=decode($1,'hex') WHERE ordinal=4",
			)
			.bind(format!(
				"{:x}",
				Sha256::digest(serde_json::to_vec(&raw[3])?)
			))
			.execute(&mut db)
			.await?;
		}
	}
	let done = execute(&mut db, &config, Cancel::default(), &Hooks::default()).await?;
	verify_final(&mut db, &done, &raw).await?;
	println!(
		"{}",
		json!({"proof":"source_engine_resume","boundaries":7,"missing_extra_changed_witness_refused":true,"cluster":monitor.summary()})
	);
	Ok(())
}

#[tokio::test]
#[ignore = "explicit corrected-sequence atomic/EOF proof; generated gzip <=2 MiB/64 records; owned PG 256 MiB/240 seconds"]
async fn source_engine_atomic_cancel_integrity_and_refusals() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240), atomic_proof()).await??;
	Ok(())
}
async fn atomic_proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let monitor = footprint::Monitor::start(pg.root().into(), pg.data_dir().join("pg_wal"));
	let result = tokio::select! {r=atomic_body(&pg,&monitor)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("owned fixture allocation cap"))};
	drop(monitor);
	pg.stop().await?;
	result
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn atomic_body(pg: &IsolatedPostgres, monitor: &footprint::Monitor) -> Result<()> {
	let raw = records();
	let (database, mut db) = fresh_db(pg).await?;
	let (_root, mut config) = fixture(&raw)?;
	config.batch_records = 64;
	ledger(pg, &config)?;
	ensure!(
		execute(
			&mut db,
			&config,
			Cancel::default(),
			&Hooks {
				fail_before_commit: true,
				..Default::default()
			}
		)
		.await
		.is_err(),
		"uncommitted batch accepted"
	);
	ensure!(
		canonical_counts(&mut db).await? == (0, 0, 0)
			&& stored(&mut db).await? == ip::RunProgress::default(),
		"failed outer batch escaped rollback"
	);
	// Exact corrected sequence reaches the pause AFTER empty MARKET preparation,
	// single combined source call, actual markets, witnesses/Seen/checkpoint.
	let mut writer = database.connect().await?;
	let owned_config = config.clone();
	let (ready, mut wait) = tokio::sync::mpsc::channel(1);
	tokio::task::LocalSet::new()
		.run_until(async {
			let actor = tokio::task::spawn_local(async move {
				execute(
					&mut writer,
					&owned_config,
					Cancel::default(),
					&Hooks {
						pause_before_commit: Some(ready),
						..Default::default()
					},
				)
				.await
			});
			tokio::time::timeout(Duration::from_secs(10), wait.recv())
				.await?
				.context("writer did not reach corrected-sequence checkpoint pause")?;
			ensure!(
				canonical_counts(&mut db).await? == (0, 0, 0)
					&& stored(&mut db).await? == ip::RunProgress::default(),
				"observer saw uncommitted checkpoint/canonical/market writes"
			);
			actor.abort();
			ensure!(
				actor.await.err().is_some_and(|e| e.is_cancelled()),
				"actor did not cancel"
			);
			sqlx::query("SELECT pg_advisory_lock($1)")
				.bind(ip::IMPORT_ADVISORY_LOCK)
				.execute(&mut db)
				.await?;
			sqlx::query("SELECT pg_advisory_unlock($1)")
				.bind(ip::IMPORT_ADVISORY_LOCK)
				.execute(&mut db)
				.await?;
			Ok::<_, anyhow::Error>(())
		})
		.await?;
	ensure!(
		canonical_counts(&mut db).await? == (0, 0, 0)
			&& stored(&mut db).await? == ip::RunProgress::default(),
		"cancelled corrected batch escaped rollback"
	);
	ensure!(
		recovery::witness_count(
			&mut db,
			&semantic_hash(&binding(&config, &Preflight::load(&config.report)?)?)?
		)
		.await?
			== 0,
		"cancelled witnesses escaped rollback"
	);
	let done = execute(&mut db, &config, Cancel::default(), &Hooks::default()).await?;
	verify_final(&mut db, &done, &raw).await?;
	// A DB commit interrupted before file publication resumes from DB, not file.
	let (_database, mut db) = fresh_db(pg).await?;
	let (_root, config) = fixture(&raw)?;
	ledger(pg, &config)?;
	ensure!(
		execute(
			&mut db,
			&config,
			Cancel::default(),
			&Hooks {
				fail_after_commit: true,
				..Default::default()
			}
		)
		.await
		.is_err(),
		"post-commit interruption missing"
	);
	ensure!(
		stored(&mut db).await?.accounting.scanned_records == 3
			&& !config.checkpoint_dir.join("source-run.json").exists(),
		"file published before interruption point"
	);
	let done = execute(&mut db, &config, Cancel::default(), &Hooks::default()).await?;
	verify_final(&mut db, &done, &raw).await?;
	// Missing costs, stale charges and exhausted free space refuse BEFORE a run
	// row or canonical batch can be created. Only synthetic charges are used.
	let (_database, mut db) = fresh_db(pg).await?;
	let (_root, config) = fixture(&raw)?;
	for rejected in 0..3 {
		ledger(pg, &config)?;
		let mut charge = source::bounded_json(&config.ledger, 65536)?;
		if rejected == 0 {
			charge["latest_history_bytes"] = Value::Null;
		} else if rejected == 1 {
			charge["measured_at"] = json!(
				(Utc::now() - TimeDelta::seconds(120)).to_rfc3339_opts(SecondsFormat::Nanos, true)
			);
			charge["valid_until"] = json!(
				(Utc::now() - TimeDelta::seconds(61)).to_rfc3339_opts(SecondsFormat::Nanos, true)
			);
		} else {
			charge["free_bytes"] = json!(0);
		}
		std::fs::write(&config.ledger, serde_json::to_vec(&charge)?)?;
		ensure!(
			execute(&mut db, &config, Cancel::default(), &Hooks::default())
				.await
				.is_err(),
			"unknown/stale/exhausted charges admitted source run"
		);
		let runs: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.import_run")
			.fetch_one(&mut db)
			.await?;
		ensure!(
			runs == 0 && canonical_counts(&mut db).await? == (0, 0, 0),
			"admission error changed canonical/checkpoint state"
		);
	}
	// Every ordinal is persisted even when no storage input is eligible.
	let (_database, mut db) = fresh_db(pg).await?;
	let refused = vec![
		json!({"id64":1,"name":null,"coords":{"x":0,"y":0,"z":0}}),
		json!({"id64":2,"name":"Synthetic","coords":null}),
		json!({"id64":"invalid","name":"Synthetic","coords":{"x":0,"y":0,"z":0}}),
	];
	let (_root, mut config) = fixture(&refused)?;
	config.batch_records = 64;
	ledger(pg, &config)?;
	let done = execute(&mut db, &config, Cancel::default(), &Hooks::default()).await?;
	ensure!(
		done.source_integrity_verified
			&& done.progress.accounting.scanned_records == 3
			&& done.progress.accounting.failed_deferred_records == 3
			&& canonical_counts(&mut db).await? == (0, 0, 0),
		"all-refused batch lost ordinals or wrote canonical state"
	);
	// Storage merge failures and physical market codec admission failures are
	// fatal transactions, never logged as source/adapter refusals.
	for scenario in 0..2 {
		let (_database, mut db) = fresh_db(pg).await?;
		let candidate = if scenario == 0 {
			[1,2].iter().map(|body|json!({"id64":42,"name":"Synthetic","coords":{"x":0,"y":0,"z":0},"bodies":[{"bodyId":body,"id64":100}]})).collect::<Vec<_>>()
		} else {
			vec![
				json!({"id64":42,"name":"Synthetic","coords":{"x":0,"y":0,"z":0},"stations":[{"id":101,"market":{"updateTime":Utc::now().to_rfc3339_opts(SecondsFormat::Nanos,true),"commodities":[{"name":"gold","supply":1,"syntheticQuotes":char::from(34).to_string().repeat(900_000)}]}}]}),
			]
		};
		let (_root, mut config) = fixture(&candidate)?;
		config.batch_records = 64;
		ledger(pg, &config)?;
		let failure = execute(&mut db, &config, Cancel::default(), &Hooks::default())
			.await
			.err()
			.context("expected fatal storage/admission refusal")?;
		ensure!(
			if scenario == 0 {
				failure.to_string().contains("alias")
			} else {
				failure.to_string().contains("byte cap")
			},
			"unexpected failure path in rollback fixture"
		);
		ensure!(
			canonical_counts(&mut db).await? == (0, 0, 0)
				&& stored(&mut db).await? == ip::RunProgress::default(),
			"storage/market failure escaped outer rollback"
		);
		let witnesses: i64 =
			sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.import_deferred")
				.fetch_one(&mut db)
				.await?;
		ensure!(
			witnesses == 0,
			"SQL/storage/admission error became source refusal"
		);
	}

	// Invalid source streams use deliberately forged aggregate claims to get past
	// stat checks. The engine must STILL validate its own CRC/JSON EOF, not trust flags.
	for corrupt in 0..4 {
		let (_database, mut db) = fresh_db(pg).await?;
		let (_root, mut config) = fixture(&raw)?;
		config.batch_records = 64;
		let mut bytes = std::fs::read(&config.source)?;
		if corrupt == 0 {
			let n = bytes.len();
			bytes[n - 8] ^= 1;
		} else if corrupt == 1 {
			bytes.truncate(bytes.len() - 4);
		} else if corrupt == 2 {
			bytes.extend_from_slice(b"invalid compressed tail");
		} else {
			let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
			e.write_all(b"[]")?;
			bytes.extend(e.finish()?);
		}
		std::fs::write(&config.source, &bytes)?;
		forge_descriptor_claims(&config, &bytes)?;
		ledger(pg, &config)?;
		ensure!(
			execute(&mut db, &config, Cancel::default(), &Hooks::default())
				.await
				.is_err(),
			"bad compressed/JSON EOF accepted"
		);
		ensure!(
			canonical_counts(&mut db).await? == (0, 0, 0)
				&& !stored(&mut db).await?.accounting.parser_eof,
			"failed final batch published canonical state/EOF"
		);
		monitor.check()?;
		pg.assert_storage_bound()?;
	}
	println!(
		"{}",
		json!({"proof":"source_engine_corrected_sequence","atomic_rollback_and_cancellation":true,"post_commit_file_lag_resume":true,"all_refused_batch":true,"bad_streams":4,"cluster":monitor.summary()})
	);
	Ok(())
}
fn forge_descriptor_claims(config: &Config, bytes: &[u8]) -> Result<()> {
	use std::os::unix::fs::MetadataExt;
	let m = std::fs::metadata(&config.source)?;
	let mut v = source::bounded_json(&config.report, 16 * 1024 * 1024)?;
	let identity = json!({"device":m.dev(),"inode":m.ino(),"links":m.nlink(),"logical_bytes":m.len(),"allocated_bytes":m.blocks()*512,"mtime":[m.mtime(),m.mtime_nsec()],"ctime":[m.ctime(),m.ctime_nsec()]});
	for key in [
		"initial_identity",
		"final_descriptor_identity",
		"final_path_identity",
	] {
		v[key] = identity.clone();
	}
	for key in ["expected_sha256", "compressed_sha256_of_read_bytes"] {
		v[key] = json!(format!("{:x}", Sha256::digest(bytes)));
	}
	for key in ["expected_length", "compressed_bytes_read"] {
		v[key] = json!(bytes.len());
	}
	std::fs::write(&config.report, serde_json::to_vec(&v)?)?;
	Ok(())
}

#[test]
fn source_path_replacement_and_report_byte_tampering_refuse() -> Result<()> {
	let (_root, config) = fixture(&records())?;
	let report = Preflight::load(&config.report)?;
	let f = report.open(&config.source)?;
	let replaced = config.source.with_file_name("replacement.gz");
	std::fs::write(&replaced, std::fs::read(&config.source)?)?;
	std::fs::rename(replaced, &config.source)?;
	ensure!(
		report.check(&f, &config.source).is_err(),
		"path replacement with identical bytes accepted"
	);
	let mut v = source::bounded_json(&config.report, 16 * 1024 * 1024)?;
	v["counts"]["selected_original_object_bytes"] = json!(u64::MAX);
	std::fs::write(&config.report, serde_json::to_vec(&v)?)?;
	ensure!(
		Preflight::load(&config.report).is_err(),
		"invalid aggregate byte claim accepted"
	);
	Ok(())
}

#[tokio::test]
#[ignore = "explicit terminal receipt repair proof; generated gzip <=2 MiB/64 records; owned PG 256 MiB/240 seconds"]
async fn source_engine_terminal_repair_without_source_reads() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240), terminal_proof()).await??;
	Ok(())
}
async fn terminal_proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let monitor = footprint::Monitor::start(pg.root().into(), pg.data_dir().join("pg_wal"));
	let result = tokio::select! {r=terminal_body(&pg,&monitor)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("owned fixture allocation cap"))};
	drop(monitor);
	pg.stop().await?;
	result
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn terminal_body(pg: &IsolatedPostgres, monitor: &footprint::Monitor) -> Result<()> {
	let (_database, mut db) = fresh_db(pg).await?;
	let (root, mut config) = fixture(&records())?;
	ledger(pg, &config)?;
	ensure!(
		execute(
			&mut db,
			&config,
			Cancel::default(),
			&Hooks {
				fail_after_eof_commit: true,
				..Default::default()
			}
		)
		.await
		.is_err(),
		"final publication fault missing"
	);
	let terminal = stored(&mut db).await?;
	ensure!(
		terminal.accounting.parser_eof
			&& terminal.accounting.decompressor_eof
			&& !terminal.accounting.completed()?,
		"terminal refusals falsely complete"
	);
	let file_path = config.checkpoint_dir.join("source-run.json");
	let old_file = std::fs::read(&file_path)?;
	let lagging: checkpoint::Checkpoint = serde_json::from_slice(&old_file)?;
	ensure!(
		!lagging.progress.accounting.parser_eof && lagging.progress.accounting.scanned_records == 8,
		"final-fault file did not lag EOF commit"
	);
	let canonical = canonical_counts(&mut db).await?;
	let clock: Value = sqlx::query_scalar("SELECT to_jsonb(c) FROM edda_market.control c")
		.fetch_one(&mut db)
		.await?;
	let witnesses: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.import_deferred")
		.fetch_one(&mut db)
		.await?;
	sqlx::raw_sql("TRUNCATE edda_galaxy_v1.import_seen,edda_galaxy_v1.import_seen_lease")
		.execute(&mut db)
		.await?;
	// A directory cannot be the gzip payload. Original synthetic source remains
	// intact: successful repair therefore proves no source open/traversal.
	let original_source = config.source.clone();
	config.source = root.path().join("payload-must-not-open");
	std::fs::create_dir(&config.source)?;
	for rejected in 0..5 {
		ledger(pg, &config)?;
		let mut charge = source::bounded_json(&config.ledger, 65536)?;
		match rejected {
			0 => charge["latest_history_bytes"] = Value::Null,
			1 => {
				charge["measured_at"] = json!(
					(Utc::now() - TimeDelta::seconds(120))
						.to_rfc3339_opts(SecondsFormat::Nanos, true)
				);
				charge["valid_until"] = json!(
					(Utc::now() - TimeDelta::seconds(61))
						.to_rfc3339_opts(SecondsFormat::Nanos, true)
				);
			}
			2 => charge["free_bytes"] = json!(0),
			3 => charge["latest_history_bytes"] = json!(1024_u64 * 1024 * 1024),
			_ => charge["overall_other_bytes"] = json!(236_990_713_146_u64),
		}
		std::fs::write(&config.ledger, serde_json::to_vec(&charge)?)?;
		ensure!(
			execute(&mut db, &config, Cancel::default(), &Hooks::default())
				.await
				.is_err(),
			"terminal repair bypassed full allocation audit"
		);
		ensure!(
			stored(&mut db).await? == terminal && std::fs::read(&file_path)? == old_file,
			"resource refusal changed terminal checkpoint"
		);
	}
	ledger(pg, &config)?;
	// Consistency failures must refuse, even though no reader would be required.
	let original_report = std::fs::read(&config.report)?;
	let mut bad_report = source::bounded_json(&config.report, 16 * 1024 * 1024)?;
	for key in ["scanned", "selected", "index_projection_eligible"] {
		bad_report["counts"][key] = json!(bad_report["counts"][key].as_u64().unwrap() + 1);
	}
	std::fs::write(&config.report, serde_json::to_vec(&bad_report)?)?;
	ensure!(
		execute(&mut db, &config, Cancel::default(), &Hooks::default())
			.await
			.is_err(),
		"terminal preflight aggregate mismatch admitted"
	);
	std::fs::write(&config.report, &original_report)?;
	sqlx::query("UPDATE edda_galaxy_v1.import_run SET last_ordinal=7")
		.execute(&mut db)
		.await?;
	ensure!(
		execute(&mut db, &config, Cancel::default(), &Hooks::default())
			.await
			.is_err(),
		"column/progress mismatch admitted"
	);
	sqlx::query("UPDATE edda_galaxy_v1.import_run SET last_ordinal=8")
		.execute(&mut db)
		.await?;
	let mut single = terminal.clone();
	single.accounting.decompressor_eof = false;
	sqlx::query("UPDATE edda_galaxy_v1.import_run SET progress=$1,decompressor_eof=false")
		.bind(serde_json::to_value(&single)?)
		.execute(&mut db)
		.await?;
	ensure!(
		execute(&mut db, &config, Cancel::default(), &Hooks::default())
			.await
			.is_err(),
		"single EOF admitted"
	);
	sqlx::query("UPDATE edda_galaxy_v1.import_run SET progress=$1,decompressor_eof=true")
		.bind(serde_json::to_value(&terminal)?)
		.execute(&mut db)
		.await?;
	let mut ahead = lagging;
	ahead.progress.markets.applied += 1;
	std::fs::write(&file_path, serde_json::to_vec(&ahead)?)?;
	ensure!(
		execute(&mut db, &config, Cancel::default(), &Hooks::default())
			.await
			.is_err(),
		"ahead terminal file admitted"
	);
	std::fs::write(&file_path, &old_file)?;
	// The structural auditor requires an idle dedicated connection; session
	// default READ ONLY keeps that boundary and independently prohibits writes.
	sqlx::query("SET default_transaction_read_only=on")
		.execute(&mut db)
		.await?;
	let repaired = execute(&mut db, &config, Cancel::default(), &Hooks::default()).await?;
	sqlx::query("SET default_transaction_read_only=off")
		.execute(&mut db)
		.await?;
	ensure!(
		repaired.already_terminal
			&& repaired.progress == terminal
			&& repaired.source_integrity_verified
			&& repaired.decompressed_bytes.is_none(),
		"terminal repair receipt differs"
	);
	let repaired_file: checkpoint::Checkpoint =
		serde_json::from_slice(&std::fs::read(&file_path)?)?;
	ensure!(
		repaired_file.progress == terminal && original_source.is_file(),
		"receipt repair or source preservation failed"
	);
	ensure!(
		canonical_counts(&mut db).await? == canonical && stored(&mut db).await? == terminal,
		"terminal repair mutated canonical/progress state"
	);
	let after_clock: Value = sqlx::query_scalar("SELECT to_jsonb(c) FROM edda_market.control c")
		.fetch_one(&mut db)
		.await?;
	let (seen,lease,after_witnesses):(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy_v1.import_seen),(SELECT count(*) FROM edda_galaxy_v1.import_seen_lease),(SELECT count(*) FROM edda_galaxy_v1.import_deferred)").fetch_one(&mut db).await?;
	ensure!(
		clock == after_clock && seen == 0 && lease == 0 && witnesses == after_witnesses,
		"terminal repair rebuilt scratch or changed market clock/evidence"
	);
	monitor.check()?;
	pg.assert_storage_bound()?;
	eprintln!(
		"synthetic terminal proof: {}",
		serde_json::to_string(&monitor.summary())?
	);
	Ok(())
}

#[test]
fn checkpoint_links_refuse_before_payload_decoding() -> Result<()> {
	use std::os::unix::fs::symlink;
	let (root, config) = fixture(&records())?;
	let report = Preflight::load(&config.report)?;
	let b = binding(&config, &report)?;
	let files = checkpoint::Files::open(&config.checkpoint_dir)?;
	let marker = root.path().join("owned-non-checkpoint-marker");
	std::fs::write(&marker, b"invalid JSON: must not decode this marker")?;
	let destination = config.checkpoint_dir.join("source-run.json");
	symlink(&marker, &destination)?;
	ensure!(
		files
			.validate(&b, &ip::RunProgress::default())
			.unwrap_err()
			.to_string()
			.contains("unsafe checkpoint input"),
		"symlink reached payload decoder"
	);
	std::fs::remove_file(&destination)?;
	std::fs::hard_link(&marker, &destination)?;
	ensure!(
		files
			.validate(&b, &ip::RunProgress::default())
			.unwrap_err()
			.to_string()
			.contains("unsafe checkpoint input"),
		"hardlink reached payload decoder"
	);
	ensure!(
		std::fs::read(marker)? == b"invalid JSON: must not decode this marker",
		"linked input changed"
	);
	Ok(())
}

#[tokio::test]
#[ignore = "exact P6 CLI-token proof; generated <=64 records/2 MiB; one owned PG <=256 MiB/240 seconds"]
async fn source_engine_token_cancellation() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240), token_proof()).await??;
	Ok(())
}
async fn token_proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let monitor = footprint::Monitor::start(pg.root().into(), pg.data_dir().join("pg_wal"));
	let result = tokio::select! {r=token_body(&pg,&monitor)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("fixture allocation bound"))};
	println!(
		"{}",
		json!({"proof":"P6_token","cluster":monitor.summary()})
	);
	drop(monitor);
	pg.stop().await?;
	result
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn token_body(pg: &IsolatedPostgres, monitor: &footprint::Monitor) -> Result<()> {
	let (database, mut db) = fresh_db(pg).await?;
	let raw = records();
	let (_root, mut config) = fixture(&raw)?;
	ledger(pg, &config)?;
	execute(
		&mut db,
		&config,
		Cancel::default(),
		&Hooks {
			stop_after: Some(3),
			..Default::default()
		},
	)
	.await?;
	let prior = stored(&mut db).await?;
	let counts = canonical_counts(&mut db).await?;
	let file = config.checkpoint_dir.join("source-run.json");
	let prior_file = std::fs::read(&file)?;
	config.batch_records = 64;
	let ordinary = Cancel::default();
	let error = execute_owned(
		database.connect().await?,
		&config,
		ordinary.clone(),
		&Hooks {
			fail_before_commit: true,
			..Default::default()
		},
	)
	.await
	.err()
	.context("synthetic rollback did not fail")?;
	ensure!(
		error
			.to_string()
			.contains("synthetic interruption before outer commit")
			&& ordinary.check().is_ok(),
		"reader cleanup mislabeled an ordinary SQL/engine failure as CLI cancellation"
	);
	ensure!(
		stored(&mut db).await? == prior && canonical_counts(&mut db).await? == counts,
		"ordinary failure escaped rollback"
	);
	let mut blocker = database.connect().await?;
	let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut blocker)
		.await?;
	let mut held = blocker.begin().await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(MARKET_ADVISORY_LOCK)
		.execute(&mut *held)
		.await?;
	let mut writer = database.connect().await?;
	sqlx::query("SET lock_timeout=0")
		.execute(&mut writer)
		.await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut writer)
		.await?;
	let token = Cancel::default();
	let child_token = token.clone();
	let owned_config = config.clone();
	tokio::task::LocalSet::new()
		.run_until(async {
			let mut actor = tokio::task::spawn_local(async move {
				execute_owned(writer, &owned_config, child_token, &Hooks::default()).await
			});
			tokio::time::timeout(Duration::from_secs(10), async {
				loop {
					let waiting_for_lock: bool =
						sqlx::query_scalar("SELECT $2=ANY(pg_blocking_pids($1))")
							.bind(pid)
							.bind(blocker_pid)
							.fetch_one(&mut db)
							.await?;
					if waiting_for_lock {
						break;
					}
					tokio::time::sleep(Duration::from_millis(10)).await;
				}
				Ok::<_, anyhow::Error>(())
			})
			.await??;
			token.cancel();
			let result = tokio::time::timeout(Duration::from_secs(2), &mut actor).await;
			if result.is_err() {
				actor.abort();
				let _ = actor.await;
				anyhow::bail!(
					"CLI token failed to interrupt blocked MARKET SQL within 2 seconds while lock remained held"
				);
			}
			let error = result
				.unwrap()?
				.err()
				.context("cancelled invocation returned terminal success")?;
			ensure!(
				error.to_string().contains("cancelled"),
				"not a cancellation error: {error}"
			);
			ensure!(
				stored(&mut db).await? == prior
					&& canonical_counts(&mut db).await? == counts
					&& std::fs::read(&file)? == prior_file,
				"blocked cancelled batch published progress/data/file"
			);
			let witnesses: i64 =
				sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.import_deferred")
					.fetch_one(&mut db)
					.await?;
			ensure!(witnesses == 0, "cancelled witnesses escaped");
			Ok::<_, anyhow::Error>(())
		})
		.await?;
	held.rollback().await?;
	// Wait for the owned disconnected backend to release session exclusion.
	tokio::time::timeout(Duration::from_secs(5), async {
		sqlx::query("SELECT pg_advisory_lock($1)")
			.bind(ip::IMPORT_ADVISORY_LOCK)
			.execute(&mut db)
			.await?;
		sqlx::query("SELECT pg_advisory_unlock($1)")
			.bind(ip::IMPORT_ADVISORY_LOCK)
			.execute(&mut db)
			.await?;
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	let done = execute_owned(
		database.connect().await?,
		&config,
		Cancel::default(),
		&Hooks::default(),
	)
	.await?;
	verify_final(&mut db, &done, &raw).await?;
	// Deterministic boundaries use the identical token used by the CLI. Before
	// EOF commit cancellation rolls it back; after commit DB is authoritative.
	for after_commit in [false, true] {
		let (database, mut db) = fresh_db(pg).await?;
		let raw = records();
		let (root, mut config) = fixture(&raw)?;
		ledger(pg, &config)?;
		let token = Cancel::default();
		let hooks = Hooks {
			cancel_before_eof_commit: !after_commit,
			cancel_after_eof_commit: after_commit,
			..Default::default()
		};
		let error = execute_owned(database.connect().await?, &config, token, &hooks)
			.await
			.err()
			.context("EOF cancellation returned success")?;
		ensure!(
			error.to_string().contains("cancelled"),
			"EOF refusal was not cancellation"
		);
		let progress = stored(&mut db).await?;
		ensure!(
			progress.accounting.scanned_records == 8
				&& progress.accounting.parser_eof == after_commit
				&& progress.accounting.decompressor_eof == after_commit,
			"EOF cancellation changed commit authority"
		);
		let file = config.checkpoint_dir.join("source-run.json");
		let prior_file = std::fs::read(&file)?;
		let checkpoint: checkpoint::Checkpoint = serde_json::from_slice(&prior_file)?;
		ensure!(
			!checkpoint.progress.accounting.parser_eof,
			"cancelled EOF receipt published"
		);
		if after_commit {
			config.source = root.path().join("must-not-read-source");
			std::fs::create_dir(&config.source)?;
			let clock: Value = sqlx::query_scalar("SELECT to_jsonb(c) FROM edda_market.control c")
				.fetch_one(&mut db)
				.await?;
			let error = execute_owned(
				database.connect().await?,
				&config,
				Cancel::default(),
				&Hooks {
					cancel_terminal_publication: true,
					..Default::default()
				},
			)
			.await
			.err()
			.context("terminal token cancellation returned success")?;
			ensure!(
				error.to_string().contains("cancelled")
					&& std::fs::read(&file)? == prior_file
					&& stored(&mut db).await? == progress,
				"terminal cancellation mutated progress or file"
			);
			let after: Value = sqlx::query_scalar("SELECT to_jsonb(c) FROM edda_market.control c")
				.fetch_one(&mut db)
				.await?;
			ensure!(clock == after, "terminal cancellation changed clock");
		}
		let done = execute_owned(
			database.connect().await?,
			&config,
			Cancel::default(),
			&Hooks::default(),
		)
		.await?;
		verify_final(&mut db, &done, &raw).await?;
		ensure!(
			done.already_terminal == after_commit,
			"wrong cancellation recovery path"
		);
		monitor.check()?;
		pg.assert_storage_bound()?;
	}
	monitor.check()?;
	pg.assert_storage_bound()?;
	Ok(())
}

#[tokio::test]
#[ignore = "exact restricted source engine integration; generated <=64 records/2 MiB; owned PG <=256 MiB/240 seconds"]
async fn source_engine_restricted_role_resume_and_terminal() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240), async {
		let mut pg = IsolatedPostgres::start().await?;
		let monitor = footprint::Monitor::start(pg.root().into(), pg.data_dir().join("pg_wal"));
		let result = tokio::select! {
			r = restricted_body(&pg,&monitor) => r,
			() = monitor.violation() => Err(anyhow::anyhow!("fixture allocation bound")),
		};
		println!(
			"{}",
			json!({"proof":"source_engine_restricted_role","cluster":monitor.summary()})
		);
		drop(monitor);
		pg.stop().await?;
		result
	})
	.await??;
	Ok(())
}
async fn restricted_body(pg: &IsolatedPostgres, monitor: &footprint::Monitor) -> Result<()> {
	let (database, mut owner) = fresh_db(pg).await?;
	sqlx::raw_sql("CREATE ROLE fixture_engine_writer LOGIN")
		.execute(&mut owner)
		.await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"REVOKE CONNECT ON DATABASE \"{}\" FROM PUBLIC",
		database.name()
	)))
	.execute(&mut owner)
	.await?;
	let pregrant =
		PgConnection::connect_with(&database.options().username("fixture_engine_writer")).await;
	ensure!(
		pregrant.is_err(),
		"fixture unexpectedly permits connection before explicit grant"
	);
	tiered::grant_import_writer(&mut owner, "fixture_engine_writer").await?;
	let raw = records();
	let (_root, config) = fixture(&raw)?;
	ledger(pg, &config)?;
	let options = database.options().username("fixture_engine_writer");
	let partial = execute_owned(
		PgConnection::connect_with(&options).await?,
		&config,
		Cancel::default(),
		&Hooks {
			stop_after: Some(3),
			..Default::default()
		},
	)
	.await?;
	ensure!(
		partial.progress.accounting.scanned_records == 3 && !partial.source_integrity_verified,
		"restricted prefix failed"
	);
	sqlx::raw_sql("TRUNCATE edda_galaxy_v1.import_seen,edda_galaxy_v1.import_seen_lease")
		.execute(&mut owner)
		.await?;
	ledger(pg, &config)?;
	let done = execute_owned(
		PgConnection::connect_with(&options).await?,
		&config,
		Cancel::default(),
		&Hooks::default(),
	)
	.await?;
	verify_final(&mut owner, &done, &raw).await?;
	let before = canonical_counts(&mut owner).await?;
	let mut db = PgConnection::connect_with(&options).await?;
	sqlx::raw_sql("SET default_transaction_read_only=on")
		.execute(&mut db)
		.await?;
	let terminal = execute_owned(db, &config, Cancel::default(), &Hooks::default()).await?;
	ensure!(
		terminal.already_terminal && terminal.progress == done.progress,
		"restricted terminal mutated coverage"
	);
	ensure!(
		canonical_counts(&mut owner).await? == before,
		"terminal changed canonical state"
	);
	tiered::audit_import_writer(&mut owner, "fixture_engine_writer").await?;
	monitor.check()?;
	owner.close().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "exact source outcome corruption proof; generated <=64 records/2 MiB; owned PG <=256 MiB/240 seconds"]
async fn source_engine_terminal_refuses_infeasible_outcomes() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240),async {
		let mut pg=IsolatedPostgres::start().await?;
		let monitor=footprint::Monitor::start(pg.root().into(),pg.data_dir().join("pg_wal"));
		let result=tokio::select! {r=terminal_outcomes_body(&pg)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("fixture allocation bound"))};
		println!("{}",json!({"proof":"terminal_outcome_conservation","cluster":monitor.summary()}));
		drop(monitor);pg.stop().await?;result
	}).await??;
	Ok(())
}
async fn terminal_outcomes_body(pg: &IsolatedPostgres) -> Result<()> {
	let (_database, mut db) = fresh_db(pg).await?;
	let raw = records();
	let (_root, mut config) = fixture(&raw[..2])?;
	ledger(pg, &config)?;
	let interrupted = execute(
		&mut db,
		&config,
		Cancel::default(),
		&Hooks {
			fail_after_eof_commit: true,
			..Default::default()
		},
	)
	.await;
	ensure!(
		interrupted.is_err(),
		"expected EOF/file-publication interruption"
	);
	let valid = stored(&mut db).await?;
	ensure!(
		valid.accounting.completed()?,
		"controlled source did not reach complete DB EOF"
	);
	let before = canonical_counts(&mut db).await?;
	let file = config.checkpoint_dir.join("source-run.json");
	std::fs::remove_file(&file)?; // Missing derived receipt must be repaired from DB only.
	let clock: String = sqlx::query_scalar("SELECT clock_high_water FROM edda_market.control")
		.fetch_one(&mut db)
		.await?;
	let original = config.source.clone();
	config.source = pg.root().join("source-is-a-directory");
	std::fs::create_dir(&config.source)?;
	let mut corrupt = valid.clone();
	corrupt.accounting.failed_deferred_records = 1;
	corrupt.accounting.index_failed_deferred_records = 1;
	corrupt.accounting.validate()?; // Valid generic accounting, impossible source run.
	sqlx::query("UPDATE edda_galaxy_v1.import_run SET progress=$1,complete=false")
		.bind(serde_json::to_value(&corrupt)?)
		.execute(&mut db)
		.await?;
	let result = execute(&mut db, &config, Cancel::default(), &Hooks::default()).await;
	ensure!(
		result.is_err(),
		"terminal repair accepted infeasible index outcomes"
	);
	ensure!(
		stored(&mut db).await? == corrupt && canonical_counts(&mut db).await? == before,
		"corrupt terminal refusal changed DB authority"
	);
	ensure!(!file.exists(), "corrupt terminal receipt was published");
	let after_clock: String =
		sqlx::query_scalar("SELECT clock_high_water FROM edda_market.control")
			.fetch_one(&mut db)
			.await?;
	ensure!(
		clock == after_clock && original.is_file(),
		"refusal changed clock or original source"
	);
	sqlx::query("UPDATE edda_galaxy_v1.import_run SET progress=$1,complete=true")
		.bind(serde_json::to_value(&valid)?)
		.execute(&mut db)
		.await?;
	let repaired = execute(&mut db, &config, Cancel::default(), &Hooks::default()).await?;
	ensure!(
		repaired.already_terminal && repaired.progress == valid,
		"valid terminal recovery failed after controlled metadata repair"
	);
	db.close().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "exact engine-to-query coverage proof; 2 generated records/2 MiB; owned PG <=256 MiB/180 seconds"]
async fn source_engine_query_facades_report_durable_coverage() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(180), async {
		let mut pg = IsolatedPostgres::start().await?;
		let monitor = footprint::Monitor::start(pg.root().into(), pg.data_dir().join("pg_wal"));
		let result = tokio::select! {
			r = query_coverage_body(&pg) => r,
			() = monitor.violation() => Err(anyhow::anyhow!("fixture allocation bound")),
		};
		println!(
			"{}",
			json!({"proof":"source_query_coverage","cluster":monitor.summary()})
		);
		drop(monitor);
		pg.stop().await?;
		result
	})
	.await??;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn query_coverage_body(pg: &IsolatedPostgres) -> Result<()> {
	let (database, mut owner) = fresh_db(pg).await?;
	let raw = records();
	let (_root, config) = fixture(&raw[..2])?;
	ledger(pg, &config)?;
	let prefix = execute(
		&mut owner,
		&config,
		Cancel::default(),
		&Hooks {
			stop_after: Some(1),
			..Default::default()
		},
	)
	.await?;
	ensure!(
		prefix.progress.accounting.scanned_records == 1,
		"prefix boundary mismatch"
	);
	sqlx::raw_sql("CREATE ROLE fixture_coverage_query LOGIN")
		.execute(&mut owner)
		.await?;
	tiered::grant_query_reader(&mut owner, "fixture_coverage_query").await?;
	let mut query =
		PgConnection::connect_with(&database.options().username("fixture_coverage_query")).await?;
	let source_hash = Preflight::load(&config.report)?.sha;
	for (scanned, status) in [(1, "partial"), (2, "complete_for_artifact")] {
		if scanned == 2 {
			ledger(pg, &config)?;
			let done = execute(&mut owner, &config, Cancel::default(), &Hooks::default()).await?;
			ensure!(
				done.progress.accounting.completed()?,
				"fixture did not complete"
			);
		}
		let charges = tiered::load_market_ledger(&config.ledger)?;
		sqlx::query("SELECT set_config('edda.galaxy_layout','tiered-v1',false),set_config('edda.market_ledger',$1,false)")
			.bind(serde_json::to_string(&charges)?).execute(&mut query).await?;
		let expected_index = json!({"status":status,"artifact_sha256":source_hash,"committed_records":scanned,"unique_systems":scanned,"invalid_unlocated_records":0});
		let expected_details = json!({"status":status,"region_id":18,"classifier":CLASSIFIER,"committed_records":1,"unique_systems":1,"includes_retained_legacy_islands":false});
		let read = tiered::read(
			&mut query,
			SystemKey {
				world: World::Live,
				address: SystemAddress::new(u64::MAX),
			},
		)
		.await?
		.context("selected system absent")?;
		ensure!(
			serde_json::to_value(&read.index_coverage)? == expected_index
				&& serde_json::to_value(&read.detail_coverage)? == expected_details,
			"typed read disagrees with durable receipt"
		);
		let projected = edda_galaxy::read_system(&mut query, u64::MAX)
			.await?
			.context("existing system facade absent")?;
		ensure!(
			projected["index_coverage"] == expected_index
				&& projected["detail_coverage"] == expected_details,
			"system projection lost coverage"
		);
		let q = edda_galaxy::CommodityQuery {
			commodity: "gold".into(),
			center_ly: [0.; 3],
			radius_ly: 10.,
			limit: 5,
			min_stock: 1,
			side: edda_galaxy::CommoditySide::Buy,
			min_demand: 1,
			quantity: None,
			max_age_seconds: None,
			include_carriers: true,
			min_pad: None,
			allow_inferred_pads: false,
			max_arrival_ls: None,
		};
		let response = edda_galaxy::tiered::find_commodity(&mut query, &q).await?;
		ensure!(
			response["results"].as_array().is_some_and(|r| r.len() == 1),
			"commodity head missing"
		);
		ensure!(
			response["index_coverage"] == expected_index
				&& response["detail_coverage"] == expected_details,
			"commodity facade lost coverage"
		);
		ensure!(
			response["coverage"] == "partial",
			"complete index fabricated market completeness"
		);
	}
	let outside = tiered::read(
		&mut query,
		SystemKey {
			world: World::Live,
			address: SystemAddress::new(0),
		},
	)
	.await?
	.context("outside index absent")?;
	ensure!(
		outside.details.is_none()
			&& outside.index_coverage.status == CoverageStatus::CompleteForArtifact,
		"index-only system lost coverage"
	);
	query.close().await?;
	owner.close().await?;
	Ok(())
}

#[test]
fn pinned_fingerprints_match_dda5901() -> anyhow::Result<()> {
	let (_root, config) = fixture(&records())?;
	let report = Preflight::load(&config.report)?;
	assert_eq!(
		binding(&config, &report)?.parser_sha256,
		"b0bbce8795f1a890afd30cef1e9fa003144f1ce76c9c6950fc51b2cf91f29e75"
	);
	Ok(())
}
