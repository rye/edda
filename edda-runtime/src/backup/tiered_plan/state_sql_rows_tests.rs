use super::*;
use edda_galaxy::tiered::{self, import_protocol as ip, markets};
use edda_galaxy_contract as contract;
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use sqlx::{Connection, PgConnection};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
type TestResult<T = ()> = anyhow::Result<T>;
fn limits() -> ReadLimits {
	ReadLimits {
		bounds: Bounds {
			rows: 64,
			row_bytes: 131_072,
			total_bytes: 2_097_152,
			key_bytes: 65536,
		},
		projection: super::super::state_projection::Limits {
			field_bytes: 65536,
			framed_bytes: 131_072,
			key_bytes: 65536,
			data_row_bytes: 262_144,
		},
		total_rows: 64,
		total_framed_bytes: 2_097_152,
		total_data_row_bytes: 4_194_304,
		projection_queries: 128,
		deadline_ms: 30000,
		expected_pg_major: 18,
	}
}
async fn quiet(db: &mut PgConnection) -> TestResult {
	sqlx::raw_sql("SET log_min_messages='panic';SET log_min_error_statement='panic';SET log_error_verbosity='terse'").execute(db).await?;
	Ok(())
}
async fn begin(db: &mut PgConnection) -> TestResult<Transaction<'_, Postgres>> {
	let mut tx = db.begin().await?;
	sqlx::raw_sql("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY;SET LOCAL search_path=pg_catalog,public;SET LOCAL row_security=off;SET LOCAL statement_timeout='10s';SET LOCAL lock_timeout='2s';SET LOCAL work_mem='1MB';SET LOCAL hash_mem_multiplier=1;SET LOCAL temp_file_limit='8MB';SET LOCAL max_parallel_workers_per_gather=0;SET LOCAL jit=off").execute(&mut *tx).await?;
	Ok(tx)
}
async fn setup(pg: &IsolatedPostgres) -> TestResult<(IsolatedDatabase, PgConnection)> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	quiet(&mut db).await?;
	tiered::migrate_tiered_through(&mut db, tiered::SNAPSHOT_TIERED_SCHEMA_VERSION).await?;
	assert_bounds(&mut db).await?;
	Ok((database, db))
}
// Counts include bootstrap metadata, scratch, and every stored application row.
// This size is a fixture envelope only, never the canonical digest encoding.
async fn assert_bounds(db: &mut PgConnection) -> TestResult<(u64, u64)> {
	let (mut rows, mut bytes) = (0u64, 0u64);
	for t in TABLES {
		let (n,b):(i64,i64)=sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT count(*),coalesce(sum(pg_catalog.octet_length(pg_catalog.to_jsonb(t)::text)),0)::bigint FROM {} t",t.relation()))).fetch_one(&mut *db).await?;
		rows += u64::try_from(n).unwrap();
		bytes += u64::try_from(b).unwrap();
	}
	anyhow::ensure!(
		rows <= 64 && bytes <= 2_097_152,
		"generated fixture bounds refused"
	);
	Ok((rows, bytes))
}
fn binding() -> TestResult<ip::SourceRunBinding> {
	let value = ip::SourceRunBinding {
		source: contract::ImportBinding {
			artifact_sha256: "ab".repeat(32),
			contract: contract::VERSION.into(),
			contract_fingerprint: contract::contract_fingerprint()?,
			parser: "strict-array-object-bytes-v2".into(),
			classifier: contract::CLASSIFIER.into(),
			transformation: tiered::SPANSH_TRANSFORMATION.into(),
			world: contract::World::Live,
			index_scope: contract::Scope::DumpWide,
			detail_scope: contract::Scope::Region18,
		},
		stage_contract: ip::VERSION.into(),
		stage_fingerprint: ip::fingerprint()?,
		parser_sha256: ip::PARSER_SHA256.to_owned(),
		adapter_sha256: ip::adapter_fingerprint()?,
		artifact_bytes: 512,
	};
	value.validate()?;
	Ok(value)
}
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn publish(db: &mut PgConnection, pg: &IsolatedPostgres, n: u64) -> TestResult {
	let (now,until,time):(String,String,String)=sqlx::query_as("SELECT edda_market.effective_now(),to_char(statement_timestamp() AT TIME ZONE 'UTC'+interval '60 seconds','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z',to_char(statement_timestamp() AT TIME ZONE 'UTC'-interval '2 seconds','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'").fetch_one(&mut *db).await?;
	let charges = markets::VerifiedCharges {
		measured_at: now.clone(),
		valid_until: until,
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(20 * 1024 * 1024 * 1024 + pg.allocated_footprint_bytes()?),
		free_bytes: Some(100 * 1024 * 1024 * 1024),
	};
	let raw: serde_json::Value = serde_json::from_str(&format!(
		r#"{{"id64":1,"name":"Generated","date":"{time}","coords":{{"x":0,"y":0,"z":0}},"population":{n},"bodies":[{{"bodyId":0,"name":"GeneratedStar","type":"Star","customDecimal":0.000007,"customObject":{{"nil":null,"precise":0.000007}}}}],"stations":[{{"id":101,"name":"GeneratedPort","market":{{"updateTime":"{time}","commodities":[{{"name":"gold","supply":{n}}}]}}}}]}}"#
	))?;
	assert!(serde_json::to_vec(&raw)?.len() < 2_097_152);
	let input = tiered::spansh_record(&raw, contract::World::Live, None)?;
	let extra: serde_json::Value = serde_json::json!({"id64":18_446_744_073_709_551_615_u64,"name":"GeneratedUnknownClock","coords":{"x":-10_000.000_007,"y":-10000,"z":-10000}});
	let (entry, evidence) = tiered::spansh_directory(&extra, contract::World::Live, None)?;
	let mut tx = db.begin().await?;
	markets::ingest_tx(&mut tx, &[], &now, &charges, None).await?;
	if n == 1 {
		tiered::ingest_index_batch_tx(
			&mut tx,
			&[
				(input.directory.clone(), input.directory_evidence.clone()),
				(entry.clone(), evidence),
			],
		)
		.await?;
	}
	let population = input
		.details
		.metadata
		.population
		.as_ref()
		.map(serde_json::to_value)
		.transpose()?;
	sqlx::query("INSERT INTO edda_galaxy_v1.system_metadata (world,address,primary_star_class_ambiguous,population,extensions) VALUES ('live','1',false,$1,'{}') ON CONFLICT (world,address) DO UPDATE SET population=excluded.population")
		.bind(population)
		.execute(&mut *tx)
		.await?;
	if n == 1 {
		seed_snapshot_chunk(&mut tx, input.directory.position_ly).await?;
	}
	let commerce = markets::ingest_tx(&mut tx, &input.commerce, &now, &charges, None).await?;
	let b = binding()?;
	let previous: Option<serde_json::Value> = sqlx::query_scalar(
		"SELECT progress FROM edda_galaxy_v1.import_run WHERE binding_hash=decode($1,'hex')",
	)
	.bind(contract::semantic_hash(&b)?)
	.fetch_optional(&mut *tx)
	.await?;
	let previous: ip::RunProgress = previous
		.map(serde_json::from_value)
		.transpose()?
		.unwrap_or_default();
	sqlx::query("INSERT INTO edda_galaxy_v1.import_run VALUES(decode($1,'hex'),$2,$3,0,false,false,false) ON CONFLICT(binding_hash) DO NOTHING").bind(contract::semantic_hash(&b)?).bind(serde_json::to_value(&b)?).bind(serde_json::to_value(&previous)?).execute(&mut *tx).await?;
	assert_eq!(previous.accounting.scanned_records, 3 * (n - 1));
	let witness = ip::DeferredWitness {
		ordinal: 3 * n,
		address: None,
		raw_record_sha256: format!("{:x}", Sha256::digest(br#"{"fixture":"unlocated"}"#)),
		index_reason: Some(ip::DeferralReason::Unlocated),
		detail_reason: None,
	};
	let mut accounting = previous.accounting;
	for (offset, address, class, raw_hash) in [
		(
			1,
			Some(input.directory.key.address),
			ip::Classification::Selected,
			contract::semantic_hash(&raw)?,
		),
		(
			2,
			Some(entry.key.address),
			ip::Classification::Outside,
			contract::semantic_hash(&extra)?,
		),
		(
			3,
			None,
			ip::Classification::InvalidUnlocated,
			witness.raw_record_sha256.clone(),
		),
	] {
		let prior = if n == 1 || address.is_none() {
			None
		} else {
			Some(ip::Seen {
				first_ordinal: offset,
				first_selected_ordinal: (offset == 1).then_some(1),
				index_committed: true,
				details_committed: offset == 1,
			})
		};
		let outcome = ip::reconstruct(
			3 * (n - 1) + offset,
			address,
			raw_hash,
			class,
			if offset == 3 { Some(&witness) } else { None },
		)?;
		accounting = ip::advance(&accounting, prior.as_ref(), &outcome)?.0;
	}
	tiered::source_outcomes::validate_committed(&accounting)?;
	let mut counts = previous.markets;
	for disposition in commerce.dispositions {
		counts.record(disposition)?;
	}
	let progress = ip::RunProgress {
		accounting,
		markets: counts,
	};
	// This is an atomic typed-storage/progress fixture, not the private importer
	// engine. Every deferred witness is attributed and inside the checkpoint.
	sqlx::query("INSERT INTO edda_galaxy_v1.import_deferred VALUES(decode($1,'hex'),$2,NULL,decode($3,'hex'),'unlocated',NULL)").bind(contract::semantic_hash(&b)?).bind(i64::try_from(witness.ordinal).unwrap()).bind(&witness.raw_record_sha256).execute(&mut *tx).await?;
	let (witness_count,last_witness):(i64,i64)=sqlx::query_as("SELECT count(*),max(ordinal) FROM edda_galaxy_v1.import_deferred WHERE binding_hash=decode($1,'hex')").bind(contract::semantic_hash(&b)?).fetch_one(&mut *tx).await?;
	ip::verify_rebuilt_accounting(
		&progress.accounting,
		&progress.accounting,
		u64::try_from(witness_count).unwrap(),
	)?;
	assert!(u64::try_from(last_witness).unwrap() <= progress.accounting.scanned_records);
	sqlx::query("INSERT INTO edda_galaxy_v1.import_run VALUES(decode($1,'hex'),$2,$3,$4,false,false,false) ON CONFLICT(binding_hash) DO UPDATE SET progress=EXCLUDED.progress,last_ordinal=EXCLUDED.last_ordinal").bind(contract::semantic_hash(&b)?).bind(serde_json::to_value(&b)?).bind(serde_json::to_value(&progress)?).bind(i64::try_from(progress.accounting.scanned_records).unwrap()).execute(&mut *tx).await?;
	tx.commit().await?;
	assert_bounds(db).await?;
	Ok(())
}
// Seed the historical SQL representation directly. The current detail writer
// requires per-system residency, which the schema-41 snapshot does not have.
async fn seed_snapshot_chunk(
	tx: &mut Transaction<'_, Postgres>,
	position: contract::PositionLy,
) -> TestResult {
	let cell = contract::Cell::root_for(position)?;
	let payload = serde_json::json!({
		"contract": contract::VERSION,
		"systems": [{
			"key": {"world": "live", "address": "1"},
			"bodies": [{
				"extensions": {"fixture": {"customObject": {
					"encoding": "source-json-v1",
					"observations": [{"value": r#"{"nil":null,"precise":0.000007}"#}]
				}}}
			}],
			"stations": []
		}]
	});
	sqlx::query("INSERT INTO edda_galaxy_v1.chunk VALUES ('live',$1,$2,0,public.cube(ARRAY[0,0,0]::float8[],ARRAY[1024,1024,1024]::float8[]),'packed',1,$3,$4)")
		.bind(cell.compact().to_vec())
		.bind(cell.readable())
		.bind(&payload)
		.bind(i32::try_from(serde_json::to_vec(&payload)?.len())?)
		.execute(&mut **tx)
		.await?;
	sqlx::query("INSERT INTO edda_galaxy_v1.membership VALUES ('live','1',$1)")
		.bind(cell.compact().to_vec())
		.execute(&mut **tx)
		.await?;
	Ok(())
}
async fn fetch(db: &mut PgConnection, l: ReadLimits) -> TestResult<Vec<RowReport>> {
	let mut tx = begin(db).await?;
	let raw = read_descriptive_rows(&mut tx, l).await;
	if let Err(reason) = &raw {
		eprintln!("fixed reader refusal: {reason}");
	}
	let r = raw.map_err(anyhow::Error::msg);
	tx.rollback().await?;
	r
}
async fn refused(db: &mut PgConnection, l: ReadLimits) -> TestResult {
	let mut tx = begin(db).await?;
	let r = read_descriptive_rows(&mut tx, l).await;
	tx.rollback().await?;
	anyhow::ensure!(r.is_err(), "descriptive refusal unexpectedly succeeded");
	Ok(())
}
async fn grant_reader(db: &mut PgConnection) -> TestResult {
	sqlx::raw_sql("CREATE ROLE fixture_descriptive_reader NOLOGIN;GRANT USAGE ON SCHEMA edda_galaxy,edda_galaxy_v1,edda_market TO fixture_descriptive_reader").execute(&mut *db).await?;
	for t in TABLES {
		let cols = t
			.columns
			.iter()
			.map(|c| c.name)
			.collect::<Vec<_>>()
			.join(",");
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"GRANT SELECT({cols}) ON {} TO fixture_descriptive_reader",
			t.relation()
		)))
		.execute(&mut *db)
		.await?;
	}
	sqlx::raw_sql(
		"GRANT SELECT ON SEQUENCE edda_galaxy_v1.source_descriptor_id_seq TO fixture_descriptive_reader",
	)
	.execute(db)
	.await?;
	Ok(())
}
async fn as_reader(db: &mut PgConnection) -> TestResult<bool> {
	let mut tx = begin(db).await?;
	sqlx::query("SET LOCAL ROLE fixture_descriptive_reader")
		.execute(&mut *tx)
		.await?;
	let rows = read_descriptive_rows(&mut tx, limits()).await;
	let seq = if rows.is_ok() {
		read_sequence_once(&mut tx, limits()).await.is_ok()
	} else {
		false
	};
	tx.rollback().await?;
	Ok(rows.is_ok() && seq)
}
async fn invariant(db: &mut PgConnection) -> TestResult<String> {
	// Private equality witness: never printed, does not establish provenance.
	let value:serde_json::Value=sqlx::query_scalar("SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(c)) FROM edda_market.control c),(SELECT jsonb_agg(to_jsonb(a)) FROM edda_market.access a),(SELECT jsonb_agg(to_jsonb(r)) FROM edda_galaxy_v1.import_run r),(SELECT jsonb_agg(to_jsonb(s)) FROM edda_galaxy_v1.import_seen s),(SELECT jsonb_agg(to_jsonb(s)) FROM edda_galaxy_v1.import_seen_lease s),(SELECT last_value FROM edda_galaxy_v1.source_descriptor_id_seq),(SELECT is_called FROM edda_galaxy_v1.source_descriptor_id_seq))").fetch_one(db).await?;
	Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&value)?)))
}
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn snapshot_proof(pg: &IsolatedPostgres) -> TestResult {
	println!("stage: setup");
	let (database, mut owner) = setup(pg).await?;
	println!("stage: initial publication");
	publish(&mut owner, pg, 1).await?;
	sqlx::raw_sql("INSERT INTO edda_galaxy_v1.import_seen VALUES(1,1,1,true,true);INSERT INTO edda_galaxy_v1.import_seen_lease VALUES(true,decode(repeat('ab',32),'hex'),'live');INSERT INTO edda_galaxy.entity(world,kind,key) VALUES('live','system','fixture'),('legacy','system','fixture'),('unknown','system','fixture')").execute(&mut owner).await?;
	// Seeded schema-41 packed extension storage (source-json-v1), observed through
	// the shared borrowed decoder. The production detail writer is not exercised here.
	{
		let mut tx = begin(&mut owner).await?;
		let plan = Projection::new("edda_galaxy_v1.chunk").map_err(anyhow::Error::msg)?;
		let row = plan
			.next(&mut tx, None, limits().projection)
			.await
			.map_err(anyhow::Error::msg)?
			.ok_or_else(|| anyhow::anyhow!("typed packed chunk absent"))?;
		let cells = plan
			.decode(&row, limits().projection)
			.map_err(anyhow::Error::msg)?;
		let at = plan
			.table()
			.columns
			.iter()
			.position(|c| c.name == "payload")
			.unwrap();
		let Cell::JsonbText(text) = cells[at] else {
			anyhow::bail!("typed extension absent")
		};
		anyhow::ensure!(
			text.contains("0.000007")
				&& text.contains("source-json-v1")
				&& text.contains("\\\"nil\\\":null"),
			"typed extension representation mismatch"
		);
		tx.rollback().await?;
	}
	let unknown:bool=sqlx::query_scalar("SELECT base_observed_seconds IS NULL AND base_observed_nanos IS NULL AND base_original_timestamp IS NULL FROM edda_galaxy_v1.directory_evidence WHERE address='18446744073709551615'").fetch_one(&mut owner).await?;
	assert!(unknown);
	let before = invariant(&mut owner).await?;
	println!("stage: old complete read");
	let old = fetch(&mut owner, limits()).await?;
	assert_eq!(old.len(), 26);
	assert!(old.iter().all(|r| !r.table.contains("import_seen")));
	assert_eq!(
		old.iter()
			.find(|r| r.table == "edda_galaxy.entity")
			.unwrap()
			.rows,
		3
	);
	assert_eq!(before, invariant(&mut owner).await?);
	let mut keeper = database.connect().await?;
	quiet(&mut keeper).await?;
	let mut keeper_tx = begin(&mut keeper).await?;
	let snapshot: String = sqlx::query_scalar("SELECT pg_catalog.pg_export_snapshot()")
		.fetch_one(&mut *keeper_tx)
		.await?;
	assert!(snapshot.len() < 128 && snapshot.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'));
	let barrier = Arc::new(Barrier {
		after: "edda_galaxy_v1.system_index",
		reached: Arc::new(Notify::new()),
		resume: Arc::new(Notify::new()),
	});
	let mut reader = database.connect().await?;
	quiet(&mut reader).await?;
	let mut tx = begin(&mut reader).await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"SET TRANSACTION SNAPSHOT '{snapshot}'"
	)))
	.execute(&mut *tx)
	.await?;
	let gate = barrier.clone();
	let read = async {
		let r = rows_with_barrier(&mut tx, limits(), Some(&gate), &mut Trace::default())
			.await
			.map_err(anyhow::Error::msg)?;
		Ok::<_, anyhow::Error>(r)
	};
	let writer = async {
		barrier.reached.notified().await;
		let result = publish(&mut owner, pg, 2).await;
		barrier.resume.notify_one();
		result
	};
	println!("stage: imported snapshot barrier");
	let (same, ()) = tokio::try_join!(read, writer)?;
	assert_eq!(old, same);
	tx.rollback().await?;
	keeper_tx.rollback().await?;
	let fresh = fetch(&mut owner, limits()).await?;
	assert_ne!(old, fresh);
	for name in [
		"edda_galaxy_v1.system_metadata",
		"edda_market.observation",
		"edda_galaxy_v1.import_run",
	] {
		assert_ne!(
			old.iter().find(|r| r.table == name),
			fresh.iter().find(|r| r.table == name)
		);
	}
	grant_reader(&mut owner).await?;
	assert!(as_reader(&mut owner).await?);
	let frozen = invariant(&mut owner).await?;
	assert_eq!(fetch(&mut owner, limits()).await?, fresh);
	assert_eq!(frozen, invariant(&mut owner).await?);
	// Sequence state is intentionally non-MVCC, read exactly once per invocation.
	sqlx::query("SELECT pg_catalog.setval('edda_galaxy_v1.source_descriptor_id_seq',99,false)")
		.execute(&mut owner)
		.await?;
	let mut tx = begin(&mut reader).await?;
	let first = read_sequence_once(&mut tx, limits())
		.await
		.map_err(anyhow::Error::msg)?;
	assert_eq!(
		first,
		SequenceState {
			last_value: 99,
			is_called: false
		}
	);
	sqlx::query("SELECT pg_catalog.setval('edda_galaxy_v1.source_descriptor_id_seq',101,true)")
		.execute(&mut owner)
		.await?;
	let second = read_sequence_once(&mut tx, limits())
		.await
		.map_err(anyhow::Error::msg)?;
	assert_eq!(
		second,
		SequenceState {
			last_value: 101,
			is_called: true
		}
	);
	assert_ne!(first, second);
	tx.rollback().await?;
	let mut l = limits();
	l.projection.field_bytes = 8;
	let mut tx = begin(&mut owner).await?;
	assert!(read_sequence_once(&mut tx, l).await.is_ok());
	l.projection.field_bytes = 7;
	assert!(read_sequence_once(&mut tx, l).await.is_err());
	tx.rollback().await?;
	let (rows, bytes) = assert_bounds(&mut owner).await?;
	println!(
		"{}",
		serde_json::json!({"proof":"descriptive_snapshot_rows_and_sequence","reports":26,"generated_rows":rows,"generated_text_bytes":bytes,"old_rows":old.iter().map(|r|r.rows).sum::<u64>(),"new_rows":fresh.iter().map(|r|r.rows).sum::<u64>(),"atomic_state_fixture_not_source_engine":true,"scratch_excluded_unchanged":true,"imported_snapshot_old_and_fresh_different":true,"restricted_complete_reader":true,"sequence_observations_non_mvcc":true})
	);
	reader.close().await?;
	keeper.close().await?;
	owner.close().await?;
	Ok(())
}
async fn wait_owned_exit(db: &mut PgConnection, pid: i32) -> TestResult {
	tokio::time::timeout(Duration::from_secs(5), async {
		loop {
			let exists: bool = sqlx::query_scalar(
				"SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity WHERE pid=$1)",
			)
			.bind(pid)
			.fetch_one(&mut *db)
			.await?;
			if !exists {
				return Ok::<_, anyhow::Error>(());
			}
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
	})
	.await??;
	Ok(())
}
async fn blocked_cleanup(database: &IsolatedDatabase, owner: &mut PgConnection) -> TestResult {
	tokio::task::LocalSet::new().run_until(async {

	let mut blocker = database.connect().await?;
	quiet(&mut blocker).await?;
	let mut held = blocker.begin().await?;
	sqlx::query("LOCK TABLE edda_galaxy_v1.system_index IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *held)
		.await?;
	let mut connection = database.connect().await?;
	quiet(&mut connection).await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut connection)
		.await?;
	let mut tx = begin(&mut connection).await?;
	let mut short = limits();
	short.deadline_ms = 150;
	assert_eq!(
		read_descriptive_rows(&mut tx, short).await.err(),
		Some("descriptive deadline")
	);
	// Reader borrowed the transaction; it injected no cleanup. The fixture drops
	// only its own caller/socket, then releases its own blocker before waiting.
	drop(tx);
	drop(connection);
	held.rollback().await?;
	wait_owned_exit(owner, pid).await?;
	let mut held = blocker.begin().await?;
	sqlx::query("LOCK TABLE edda_galaxy_v1.system_index IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *held)
		.await?;
	let mut connection = database.connect().await?;
	quiet(&mut connection).await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut connection)
		.await?;
	let job = tokio::task::spawn_local(async move {
		let mut tx = begin(&mut connection).await?;
		let result = read_descriptive_rows(&mut tx, limits()).await;
		drop(tx);
		connection.close().await?;
		Ok::<_, anyhow::Error>(result)
	});
	tokio::time::timeout(Duration::from_secs(2),async {loop {let waiting:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_locks WHERE pid=$1 AND locktype='relation' AND NOT granted)").bind(pid).fetch_one(&mut *owner).await?;if waiting{return Ok::<_,anyhow::Error>(());}anyhow::ensure!(!job.is_finished(),"owned reader ended before barrier");tokio::time::sleep(Duration::from_millis(5)).await;}}).await??;
	job.abort();
	assert!(job.await.unwrap_err().is_cancelled());
	held.rollback().await?;
	wait_owned_exit(owner, pid).await?;
	blocker.close().await?;
	Ok(())
	}).await
}
#[expect(
	clippy::too_many_lines,
	reason = "the fixture carries one owned state through the proof and its intermediate assertions"
)]
async fn limits_proof(pg: &IsolatedPostgres) -> TestResult {
	println!("stage: setup");
	let (database, mut owner) = setup(pg).await?;
	println!("stage: initial publication");
	publish(&mut owner, pg, 1).await?;
	println!("stage: limits baseline");
	let mut tx = begin(&mut owner).await?;
	let mut trace = Trace::default();
	let reports = rows_with_barrier(&mut tx, limits(), None, &mut trace)
		.await
		.map_err(anyhow::Error::msg)?;
	tx.rollback().await?;
	let rows = reports.iter().map(|r| r.rows).sum::<u64>();
	let frames = reports.iter().map(|r| r.framed_bytes).sum::<u64>();
	let table_rows = reports.iter().map(|r| r.rows).max().unwrap();
	let table_frames = reports.iter().map(|r| r.framed_bytes).max().unwrap();
	assert_eq!(trace.queries, 26 + u32::try_from(rows).unwrap());
	assert!(trace.wire < 4_194_304);
	let mut exact = limits();
	exact.total_rows = rows;
	exact.bounds.rows = table_rows;
	exact.total_framed_bytes = frames;
	exact.bounds.total_bytes = table_frames;
	exact.projection_queries = trace.queries;
	assert!(exact.valid());
	assert_eq!(reports, fetch(&mut owner, exact).await?);
	let mut less = exact;
	less.total_rows -= 1;
	assert!(less.valid());
	refused(&mut owner, less).await?;
	let mut less = exact;
	less.bounds.rows -= 1;
	assert!(less.valid());
	refused(&mut owner, less).await?;
	let mut less = exact;
	less.total_framed_bytes -= 1;
	assert!(less.valid());
	refused(&mut owner, less).await?;
	let mut less = exact;
	less.bounds.total_bytes -= 1;
	assert!(less.valid());
	refused(&mut owner, less).await?;
	let mut less = exact;
	less.projection_queries -= 1;
	assert!(less.valid());
	refused(&mut owner, less).await?;
	let mut wire = limits();
	wire.total_data_row_bytes = trace.wire + 1024;
	wire.projection.data_row_bytes = 262_144.min(wire.total_data_row_bytes);
	assert!(wire.valid());
	assert_eq!(reports, fetch(&mut owner, wire).await?);
	wire.total_data_row_bytes -= 1;
	wire.projection.data_row_bytes = wire
		.projection
		.data_row_bytes
		.min(wire.total_data_row_bytes);
	assert!(wire.valid());
	refused(&mut owner, wire).await?;
	let mut per = limits();
	per.projection.data_row_bytes = trace.max_wire;
	assert!(per.valid());
	assert_eq!(reports, fetch(&mut owner, per).await?);
	per.projection.data_row_bytes -= 1;
	assert!(per.valid());
	refused(&mut owner, per).await?;
	let mut per = limits();
	per.projection.framed_bytes = trace.max_frame;
	per.bounds.row_bytes = trace.max_frame;
	assert!(per.valid());
	assert_eq!(reports, fetch(&mut owner, per).await?);
	per.projection.framed_bytes -= 1;
	per.bounds.row_bytes -= 1;
	assert!(per.valid());
	refused(&mut owner, per).await?;
	let mut per = limits();
	per.projection.key_bytes = usize::try_from(trace.max_key).unwrap();
	per.bounds.key_bytes = usize::try_from(trace.max_key).unwrap();
	assert!(per.valid());
	assert_eq!(reports, fetch(&mut owner, per).await?);
	per.projection.key_bytes -= 1;
	per.bounds.key_bytes -= 1;
	assert!(per.valid());
	refused(&mut owner, per).await?;
	let max_field:i64=sqlx::query_scalar("SELECT greatest((SELECT max(octet_length(shape::text)) FROM edda_galaxy.migration),(SELECT max(octet_length(shape::text)) FROM edda_galaxy_v1.migration))::bigint").fetch_one(&mut owner).await?;
	let mut per = limits();
	per.projection.field_bytes = u64::try_from(max_field).unwrap();
	assert!(per.valid());
	assert_eq!(reports, fetch(&mut owner, per).await?);
	per.projection.field_bytes -= 1;
	refused(&mut owner, per).await?;
	println!("stage: capabilities");
	grant_reader(&mut owner).await?;
	assert!(as_reader(&mut owner).await?);
	for (revoke, restore) in [
		(
			"REVOKE USAGE ON SCHEMA edda_market FROM fixture_descriptive_reader",
			"GRANT USAGE ON SCHEMA edda_market TO fixture_descriptive_reader",
		),
		(
			"REVOKE SELECT(name) ON edda_galaxy_v1.system_index FROM fixture_descriptive_reader",
			"GRANT SELECT(name) ON edda_galaxy_v1.system_index TO fixture_descriptive_reader",
		),
		(
			"REVOKE SELECT ON SEQUENCE edda_galaxy_v1.source_descriptor_id_seq FROM fixture_descriptive_reader",
			"GRANT SELECT ON SEQUENCE edda_galaxy_v1.source_descriptor_id_seq TO fixture_descriptive_reader",
		),
		(
			"REVOKE EXECUTE ON FUNCTION public.cube_dim(public.cube) FROM PUBLIC",
			"GRANT EXECUTE ON FUNCTION public.cube_dim(public.cube) TO PUBLIC",
		),
		(
			"ALTER TABLE edda_galaxy.entity ENABLE ROW LEVEL SECURITY",
			"ALTER TABLE edda_galaxy.entity DISABLE ROW LEVEL SECURITY",
		),
	] {
		sqlx::raw_sql(revoke).execute(&mut owner).await?;
		assert!(!as_reader(&mut owner).await?);
		sqlx::raw_sql(restore).execute(&mut owner).await?;
		assert!(as_reader(&mut owner).await?);
	}
	println!("stage: context refusals");
	{
		let mut tx = begin(&mut owner).await?;
		sqlx::raw_sql("SET LOCAL work_mem='64kB';SET LOCAL temp_file_limit=0")
			.execute(&mut *tx)
			.await?;
		assert!(read_descriptive_rows(&mut tx, limits()).await.is_err());
		tx.rollback().await?;
	}
	for change in [
		"SET TRANSACTION ISOLATION LEVEL READ COMMITTED",
		"SET TRANSACTION READ WRITE",
		"SET LOCAL work_mem='8MB'",
		"SET LOCAL hash_mem_multiplier=2",
		"SET LOCAL temp_file_limit=-1",
		"SET LOCAL max_parallel_workers_per_gather=1",
		"SET LOCAL jit=on",
		"SET LOCAL log_min_messages='warning'",
		"SET LOCAL log_min_error_statement='error'",
		"SET LOCAL log_error_verbosity='default'",
		"SET LOCAL row_security=on",
		"SET LOCAL search_path=pg_catalog,public,absent",
		"SET LOCAL statement_timeout=0",
		"SET LOCAL lock_timeout=0",
	] {
		let mut tx = begin(&mut owner).await?;
		sqlx::raw_sql(change).execute(&mut *tx).await?;
		assert!(read_descriptive_rows(&mut tx, limits()).await.is_err());
		assert!(read_sequence_once(&mut tx, limits()).await.is_err());
		tx.rollback().await?;
	}
	let mut mismatch = limits();
	mismatch.expected_pg_major = 17;
	refused(&mut owner, mismatch).await?;
	let mut short = limits();
	short.deadline_ms = 1;
	refused(&mut owner, short).await?;
	// Implicit temp namespace is per-session: never reuse this connection for
	// a supposed admitted context after dropping its temporary relation.
	let mut temporary = database.connect().await?;
	quiet(&mut temporary).await?;
	sqlx::query("CREATE TEMP TABLE owned_shadow(v int)")
		.execute(&mut temporary)
		.await?;
	refused(&mut temporary, limits()).await?;
	temporary.close().await?;
	// Stale SQLx handle with otherwise admitted session defaults is refused.
	let mut stale = database.connect().await?;
	quiet(&mut stale).await?;
	sqlx::raw_sql("SET default_transaction_isolation='repeatable read';SET default_transaction_read_only=on;SET search_path=pg_catalog,public;SET row_security=off;SET statement_timeout='10s';SET lock_timeout='2s';SET work_mem='1MB';SET hash_mem_multiplier=1;SET temp_file_limit='8MB';SET max_parallel_workers_per_gather=0;SET jit=off").execute(&mut stale).await?;
	let mut tx = stale.begin().await?;
	sqlx::raw_sql("COMMIT").execute(&mut *tx).await?;
	assert!(read_descriptive_rows(&mut tx, limits()).await.is_err());
	assert!(read_sequence_once(&mut tx, limits()).await.is_err());
	drop(tx);
	stale.close().await?;
	println!("stage: guarded values");
	// SQL-type-only negatives: these are intentionally not business-valid facts.
	sqlx::query("INSERT INTO edda_galaxy.entity VALUES('unknown','system','oversize',jsonb_build_object('fixture',repeat('x',65537)),'{\"v\":[],\"x\":{}}')").execute(&mut owner).await?;
	assert_bounds(&mut owner).await?;
	refused(&mut owner, limits()).await?;
	sqlx::query("DELETE FROM edda_galaxy.entity")
		.execute(&mut owner)
		.await?;
	sqlx::query("INSERT INTO edda_galaxy.evidence(hash,observed_at,source) VALUES('fixture','infinity','fixture')").execute(&mut owner).await?;
	refused(&mut owner, limits()).await?;
	sqlx::query("DELETE FROM edda_galaxy.evidence")
		.execute(&mut owner)
		.await?;
	assert_eq!(reports, fetch(&mut owner, limits()).await?);
	println!("stage: owned cancellation");
	blocked_cleanup(&database, &mut owner).await?;
	assert_eq!(reports, fetch(&mut owner, limits()).await?);
	let (n, b) = assert_bounds(&mut owner).await?;
	println!(
		"{}",
		serde_json::json!({"proof":"descriptive_limits_abort_and_refusals","generated_rows":n,"generated_text_bytes":b,"rows":rows,"frames":frames,"queries_including_eof":trace.queries,"data_row_bytes":trace.wire,"largest_data_row":trace.max_wire,"largest_frame":trace.max_frame,"largest_key":trace.max_key,"no_partial_success":true,"sql_type_only_negatives":true,"owned_deadline_abort_unwind":true})
	);
	owner.close().await?;
	Ok(())
}
async fn monitored(snapshot: bool) -> TestResult {
	tokio::time::timeout(Duration::from_secs(240),async {
		let mut pg=IsolatedPostgres::start().await?;let root=pg.root().to_path_buf();let (mut allocated,mut logical,mut samples)=(0u64,0u64,0u64);
		let result={let watch=async {loop {let a=pg.allocated_footprint_bytes()?;let l=pg.footprint_bytes()?;allocated=allocated.max(a);logical=logical.max(l);samples+=1;anyhow::ensure!(a<=268_435_456&&l<=268_435_456,"S13 resource bound failed");tokio::time::sleep(Duration::from_millis(20)).await;}};
		let proof=async {if snapshot {snapshot_proof(&pg).await}else{limits_proof(&pg).await}};
		tokio::select!{r=proof=>r.map_err(|_|anyhow::anyhow!("S13 generated proof diagnostic; see last fixed stage")),r=watch=>r}};
		let stopped=pg.stop().await;drop(pg);let cleaned=!root.exists();println!("{}",serde_json::json!({"resource":"S13","allocated_sample_peak":allocated,"logical_sample_peak":logical,"samples":samples,"period_ms":20,"cap_bytes":268_435_456,"cleanup_confirmed":cleaned,"limitations":"inode-deduplicated fixture scans; startup/synchronous transients unsampled; not absolute peak, RSS or quota"}));stopped?;anyhow::ensure!(cleaned&&samples>0,"S13 owned cleanup incomplete");result
	}).await.map_err(|_|anyhow::anyhow!("S13 whole proof 240s timeout; stop, no resource retry"))?
}
#[tokio::test]
#[ignore = "S13 owned generated snapshot fixture only,256MiB/240s"]
async fn descriptive_snapshot_rows_and_sequence() -> TestResult {
	monitored(true).await
}
#[tokio::test]
#[ignore = "S13 owned generated refusals fixture only,256MiB/240s"]
async fn descriptive_limits_abort_and_refusals() -> TestResult {
	monitored(false).await
}
