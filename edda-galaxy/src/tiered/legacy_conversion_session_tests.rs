use super::*;
use crate::test_footprint as footprint;
use chrono::{SecondsFormat, TimeDelta, Utc};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use std::io::Write;
fn key(id: u64) -> SystemKey {
	SystemKey {
		world: World::Live,
		address: SystemAddress::new(id),
	}
}
fn raw(id: u64) -> Value {
	json!({"id64":id,"name":"Synthetic retained","coords":{"x":200_000,"y":0,"z":0},"date":"2026-10-18T00:00:00Z","population":0,"bodies":[{"bodyId":1,"id64":777,"name":"Body","updateTime":"2026-10-18T00:00:00Z","materials":{"Iron":0.000_007}}]})
}
async fn source(db: &mut PgConnection, records: &[Value]) -> Result<()> {
	ensure!(records.len() <= 64, "fixture record bound");
	let bytes = serde_json::to_vec(records)?;
	ensure!(bytes.len() <= 2 * 1024 * 1024, "fixture decoded bound");
	let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
	gz.write_all(&bytes)?;
	ensure!(
		gz.finish()?.len() <= 2 * 1024 * 1024,
		"fixture compressed bound"
	);
	crate::ingest_spansh_chunk(&mut *db, records, "synthetic retained source").await?;
	let bounded:bool=sqlx::query_scalar("SELECT NOT EXISTS(SELECT FROM edda_galaxy.system_record_chunk WHERE raw_bytes>2097152 OR octet_length(payload)>2097152 OR entries>64)").fetch_one(db).await?;
	ensure!(bounded, "stored synthetic artifact bound");
	Ok(())
}
fn free_bytes(path: &Path) -> Result<u64> {
	let output = std::process::Command::new("df")
		.arg("-k")
		.arg(path)
		.output()?;
	ensure!(output.status.success(), "owned fixture df failed");
	let text = std::str::from_utf8(&output.stdout)?;
	let free = text
		.lines()
		.last()
		.context("df row missing")?
		.split_whitespace()
		.nth(3)
		.context("df free missing")?
		.parse::<u64>()?;
	free.checked_mul(1024).context("df free overflow")
}
fn ledger(pg: &IsolatedPostgres, path: &Path) -> Result<()> {
	let now: chrono::DateTime<Utc> = std::time::SystemTime::now().into();
	// Zero external charges are explicit ONLY for these owned synthetic fixtures.
	let charges = markets::VerifiedCharges {
		measured_at: (now - TimeDelta::seconds(1)).to_rfc3339_opts(SecondsFormat::Nanos, true),
		valid_until: (now + TimeDelta::seconds(59)).to_rfc3339_opts(SecondsFormat::Nanos, true),
		latest_history_bytes: Some(0),
		staging_bytes: Some(0),
		backup_bytes: Some(0),
		overall_other_bytes: Some(20 * 1024 * 1024 * 1024 + pg.allocated_footprint_bytes()?),
		free_bytes: Some(free_bytes(pg.root())?),
	};
	std::fs::write(path, serde_json::to_vec(&charges)?)?;
	Ok(())
}
async fn fresh(pg: &IsolatedPostgres) -> Result<(IsolatedDatabase, PgConnection)> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_tiered(&mut db).await?;
	Ok((database, db))
}
async fn state(db: &mut PgConnection) -> Result<Value> {
	Ok(sqlx::query_scalar("SELECT jsonb_build_object('indexes',(SELECT count(*) FROM edda_galaxy_v1.system_index),'names',(SELECT jsonb_agg(name ORDER BY address) FROM edda_galaxy_v1.system_index),'members',(SELECT count(*) FROM edda_galaxy_v1.membership),'progress',(SELECT coalesce(jsonb_agg(to_jsonb(p)||jsonb_build_object('xmin',xmin::text)),'[]') FROM edda_galaxy_v1.conversion_progress p),'clock',(SELECT to_jsonb(c) FROM edda_market.control c),'markets',(SELECT count(*) FROM edda_market.observation))").fetch_one(db).await?)
}
async fn cleanup(db: &mut PgConnection) -> Result<()> {
	tokio::time::timeout(Duration::from_secs(5), async {
		sqlx::query("SELECT pg_advisory_lock($1)")
			.bind(OLD_LOCK)
			.execute(&mut *db)
			.await?;
		let released: bool = sqlx::query_scalar("SELECT pg_advisory_unlock($1)")
			.bind(OLD_LOCK)
			.fetch_one(db)
			.await?;
		ensure!(released, "fixture cleanup barrier failed");
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	Ok(())
}
async fn invoke(database: &IsolatedDatabase, id: u64, path: &Path) -> Result<ConversionReport> {
	convert_one(
		database.connect().await?,
		key(id),
		path.into(),
		Cancellation::default(),
	)
	.await
}
fn converted(report: ConversionReport) -> Result<Reference> {
	match report {
		ConversionReport::Converted { reference, binding } => {
			ensure!(
				binding == AcceptedBinding::current()?.digest(),
				"wrong converted binding"
			);
			Ok(reference)
		}
		_ => anyhow::bail!("expected actual conversion"),
	}
}
#[tokio::test]
#[ignore = "exact P8 mapping/skip lifecycle: synthetic <=64 records/2 MiB, one owned PG <=256 MiB/240s"]
async fn retained_session_binding_revalidation_and_admission() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240), binding_proof()).await??;
	Ok(())
}
async fn binding_proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let monitor = footprint::Monitor::start(pg.root().into(), pg.data_dir().join("pg_wal"));
	let result = tokio::select! {r=binding_body(&pg)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("fixture allocation bound"))};
	println!(
		"{}",
		json!({"proof":"P8_binding_admission","cluster":monitor.summary(),"passed":result.is_ok()})
	);
	drop(monitor);
	pg.stop().await?;
	result
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn binding_body(pg: &IsolatedPostgres) -> Result<()> {
	let (database, mut db) = fresh(pg).await?;
	let temp = tempfile::tempdir()?;
	let path = temp.path().join("ledger.json");
	ledger(pg, &path)?;
	source(&mut db, &[raw(1), raw(2)]).await?;
	let first = converted(invoke(&database, 1, &path).await?)?;
	let before = state(&mut db).await?;
	match invoke(&database, 1, &path).await? {
		ConversionReport::Skipped { reference, binding } => ensure!(
			reference == first && binding == AcceptedBinding::current()?.digest(),
			"skip evidence changed"
		),
		_ => anyhow::bail!("current binding failed to skip"),
	}
	ensure!(
		state(&mut db).await? == before,
		"skip wrote progress or clock"
	);
	// NULL and old binding must really read/verify, never merely relabel a row.
	for binding in [None, Some(vec![0u8; 32])] {
		sqlx::query("UPDATE edda_galaxy_v1.conversion_progress SET conversion_binding=$1")
			.bind(binding)
			.execute(&mut db)
			.await?;
		let prior = state(&mut db).await?;
		let payload: Vec<u8> =
			sqlx::query_scalar("SELECT payload FROM edda_galaxy.system_record_chunk WHERE hash=$1")
				.bind(&first.chunk)
				.fetch_one(&mut db)
				.await?;
		sqlx::query(
			"UPDATE edda_galaxy.system_record_chunk SET payload=decode('00','hex') WHERE hash=$1",
		)
		.bind(&first.chunk)
		.execute(&mut db)
		.await?;
		ensure!(
			invoke(&database, 1, &path).await.is_err(),
			"old binding skipped corrupt source"
		);
		ensure!(
			state(&mut db).await? == prior,
			"failed revalidation relabeled marker"
		);
		sqlx::query("UPDATE edda_galaxy.system_record_chunk SET payload=$2 WHERE hash=$1")
			.bind(&first.chunk)
			.bind(payload)
			.execute(&mut db)
			.await?;
		converted(invoke(&database, 1, &path).await?)?;
	}
	sqlx::query("UPDATE edda_galaxy_v1.conversion_progress SET legacy_ordinal=64")
		.execute(&mut db)
		.await?;
	ensure!(
		invoke(&database, 1, &path).await.is_err(),
		"malformed current marker accepted"
	);
	sqlx::query("UPDATE edda_galaxy_v1.conversion_progress SET legacy_ordinal=$1")
		.bind(i32::from(first.ordinal))
		.execute(&mut db)
		.await?;
	// A shared-envelope fixture lets us remove membership in isolation.
	let original_cell = storage::membership(&mut db, key(1)).await?.unwrap();
	set_packed(&mut db, World::Live, original_cell, true).await?;
	// Removing only fixture membership exercises the compiled presence gate.
	let cell: Vec<u8> = sqlx::query_scalar(
		"DELETE FROM edda_galaxy_v1.membership WHERE address='1' RETURNING cell",
	)
	.fetch_one(&mut db)
	.await?;
	let payload: Vec<u8> =
		sqlx::query_scalar("SELECT payload FROM edda_galaxy.system_record_chunk WHERE hash=$1")
			.bind(&first.chunk)
			.fetch_one(&mut db)
			.await?;
	sqlx::query(
		"UPDATE edda_galaxy.system_record_chunk SET payload=decode('00','hex') WHERE hash=$1",
	)
	.bind(&first.chunk)
	.execute(&mut db)
	.await?;
	ensure!(
		invoke(&database, 1, &path).await.is_err(),
		"missing member skipped source validation"
	);
	sqlx::query("UPDATE edda_galaxy.system_record_chunk SET payload=$2 WHERE hash=$1")
		.bind(&first.chunk)
		.bind(payload)
		.execute(&mut db)
		.await?;
	sqlx::query("INSERT INTO edda_galaxy_v1.membership VALUES('live','1',$1)")
		.bind(cell)
		.execute(&mut db)
		.await?;
	ensure!(
		matches!(
			invoke(&database, 1, &path).await?,
			ConversionReport::Skipped { .. }
		),
		"restored valid membership did not skip"
	);
	let original = storage::details(&mut db, key(1)).await?.unwrap();
	// Updating sibling2 causes normal old compaction to move cold record1.
	let mut sibling = raw(2);
	sibling["date"] = json!("2026-11-01T00:00:00Z");
	sibling["name"] = json!("Changed sibling");
	source(&mut db, &[sibling]).await?;
	let changed = converted(invoke(&database, 1, &path).await?)?;
	ensure!(
		changed != first,
		"fixture failed to force compaction reference change"
	);
	ensure!(
		serde_json::to_vec(&storage::details(&mut db, key(1)).await?.unwrap())?
			== serde_json::to_vec(&original)?,
		"compaction refreshed field witnesses"
	);
	let newer = spansh_record(
		&json!({"id64":1,"name":"New canonical","coords":{"x":200_000,"y":0,"z":0},"population":99,"date":"2026-11-03T00:00:00Z"}),
		World::Live,
		None,
	)?;
	ingest_details(&mut db, &newer).await?;
	let overlay = json!({"$schemaRef":"https://eddn.edcd.io/schemas/journal/1","header":{"gameversion":"4.0.0"},"message":{"event":"Location","timestamp":"2026-11-04T00:00:00Z","SystemAddress":1,"StarSystem":"Overlay winner","StarPos":[200_000,0,0]}});
	let report = crate::ingest_eddn(&mut db, &overlay, "fixture overlay").await?;
	ensure!(report.applied > 0, "fixture overlay was not admitted");
	let mut updated = raw(1);
	updated["date"] = json!("2026-11-02T00:00:00Z");
	updated["name"] = json!("Legacy changed");
	source(&mut db, &[updated]).await?;
	converted(invoke(&database, 1, &path).await?)?;
	ensure!(
		storage::details(&mut db, key(1))
			.await?
			.unwrap()
			.metadata
			.population
			.unwrap()
			.value
			== 99,
		"new V1 winner lost"
	);
	ensure!(
		read(&mut db, key(1)).await?.unwrap().name.unwrap().value == "Overlay winner",
		"new overlay lost"
	);
	let prior = state(&mut db).await?;
	sqlx::query("UPDATE edda_galaxy.system_record_location SET address='999' WHERE address='1'")
		.execute(&mut db)
		.await?;
	match invoke(&database, 1, &path).await? {
		ConversionReport::NoSource { key: found } => ensure!(found == key(1), "wrong absent key"),
		_ => anyhow::bail!("missing source was not explicit"),
	}
	ensure!(
		state(&mut db).await? == prior,
		"missing source erased target authority"
	);
	sqlx::query("UPDATE edda_galaxy.system_record_location SET address='1' WHERE address='999'")
		.execute(&mut db)
		.await?;
	// Commerce preserves prior NULL marker and clock, or creates no marker.
	sqlx::query("UPDATE edda_galaxy_v1.conversion_progress SET conversion_binding=NULL")
		.execute(&mut db)
		.await?;
	let mut commercial = raw(1);
	commercial["stations"] =
		json!([{"id":55,"market":{"updateTime":"2026-10-18T00:00:00Z","commodities":[]}}]);
	source(&mut db, &[commercial.clone()]).await?;
	let prior = state(&mut db).await?;
	match invoke(&database, 1, &path).await? {
		ConversionReport::DeferredCommerce { reference } => {
			ensure!(reference.key == key(1), "wrong deferred key");
		}
		_ => anyhow::bail!("commerce did not defer"),
	}
	ensure!(
		state(&mut db).await? == prior,
		"commerce deferral changed prior marker or clock"
	);
	commercial["id64"] = json!(3);
	source(&mut db, &[commercial]).await?;
	ensure!(
		matches!(
			invoke(&database, 3, &path).await?,
			ConversionReport::DeferredCommerce { .. }
		),
		"new commerce accepted"
	);
	ensure!(
		state(&mut db).await? == prior,
		"new deferred record created marker"
	);
	for case in 0..5 {
		ledger(pg, &path)?;
		let mut charges: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
		match case {
			0 => charges["backup_bytes"] = Value::Null,
			1 => {
				charges["measured_at"] = json!("2020-01-01T00:00:00Z");
				charges["valid_until"] = json!("2020-01-01T00:00:01Z");
			}
			2 => charges["free_bytes"] = json!(0),
			3 => charges["latest_history_bytes"] = json!(1_073_741_824_u64),
			_ => charges["overall_other_bytes"] = json!(236_990_713_146_u64),
		}
		std::fs::write(&path, serde_json::to_vec(&charges)?)?;
		ensure!(
			invoke(&database, 2, &path).await.is_err(),
			"ledger refusal bypassed"
		);
		ensure!(state(&mut db).await? == prior, "ledger refusal wrote state");
		cleanup(&mut db).await?;
	}
	ledger(pg, &path)?;
	// Refuse input sessions with existing transactions/locks and non-Live keys.
	let mut caller = database.connect().await?;
	sqlx::query("BEGIN").execute(&mut caller).await?;
	ensure!(
		convert_one(caller, key(2), path.clone(), Cancellation::default())
			.await
			.is_err(),
		"caller transaction accepted"
	);
	let mut caller = database.connect().await?;
	sqlx::query("SELECT pg_advisory_lock(123456)")
		.execute(&mut caller)
		.await?;
	ensure!(
		convert_one(caller, key(2), path.clone(), Cancellation::default())
			.await
			.is_err(),
		"caller advisory lock accepted"
	);
	let mut caller = database.connect().await?;
	sqlx::query("SET default_transaction_read_only=on")
		.execute(&mut caller)
		.await?;
	ensure!(
		convert_one(caller, key(2), path.clone(), Cancellation::default())
			.await
			.is_err(),
		"read-only input was silently made writable"
	);
	ensure!(
		state(&mut db).await? == prior,
		"read-only failure changed authority"
	);
	let mut wrong = key(2);
	wrong.world = World::Legacy;
	ensure!(
		convert_one(
			database.connect().await?,
			wrong,
			path.clone(),
			Cancellation::default()
		)
		.await
		.is_err(),
		"nonLive accepted"
	);
	// A writer's lock is never unlocked by the refused converter. After its
	// commit, the next invocation must use the freshly committed reference.
	let mut writer = database.connect().await?;
	sqlx::query("SELECT pg_advisory_lock($1)")
		.bind(OLD_LOCK)
		.execute(&mut writer)
		.await?;
	ensure!(
		tokio::time::timeout(Duration::from_secs(2), invoke(&database, 2, &path))
			.await?
			.is_err(),
		"active writer exclusion ignored"
	);
	ensure!(
		state(&mut db).await? == prior,
		"active writer refusal changed authority"
	);
	let other: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
		.bind(OLD_LOCK)
		.fetch_one(&mut db)
		.await?;
	ensure!(!other, "unowned writer lock released");
	let mut latest = raw(2);
	latest["date"] = json!("2026-11-03T00:00:00Z");
	latest["name"] = json!("Writer committed");
	source(&mut writer, &[latest]).await?;
	sqlx::query("SELECT pg_advisory_unlock($1)")
		.bind(OLD_LOCK)
		.execute(&mut writer)
		.await?;
	converted(invoke(&database, 2, &path).await?)?;
	ensure!(
		read(&mut db, key(2)).await?.unwrap().name.unwrap().value == "Writer committed",
		"snapshot preceded exclusion"
	);
	cleanup(&mut db).await?;
	pg.assert_storage_bound()?;
	Ok(())
}
#[tokio::test]
#[ignore = "exact P8 atomic lifecycle: synthetic <=64 records/2 MiB, one owned PG <=256 MiB/240s"]
async fn retained_session_atomic_token_abort_and_commit_race() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240), atomic_proof()).await??;
	Ok(())
}
async fn atomic_proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let monitor = footprint::Monitor::start(pg.root().into(), pg.data_dir().join("pg_wal"));
	let result = tokio::select! {r=atomic_body(&pg)=>r,()=monitor.violation()=>Err(anyhow::anyhow!("fixture allocation bound"))};
	println!(
		"{}",
		json!({"proof":"P8_atomic_cancellation","cluster":monitor.summary(),"passed":result.is_ok()})
	);
	drop(monitor);
	pg.stop().await?;
	result
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn atomic_body(pg: &IsolatedPostgres) -> Result<()> {
	let (database, mut db) = fresh(pg).await?;
	let temp = tempfile::tempdir()?;
	let path = temp.path().join("ledger.json");
	ledger(pg, &path)?;
	source(&mut db, &[raw(1)]).await?;
	let before = state(&mut db).await?;
	ensure!(
		owned(
			database.connect().await?,
			key(1),
			&path,
			Cancellation::default(),
			&Hooks {
				fail_before_commit: true,
				..Default::default()
			}
		)
		.await
		.is_err(),
		"controlled rollback did not fail"
	);
	cleanup(&mut db).await?;
	ensure!(
		state(&mut db).await? == before,
		"first-copy rollback escaped"
	);
	// Observer sees neither the canonical write nor bound marker while paused.
	for abort in [false, true] {
		let (ready, mut wait) = tokio::sync::mpsc::channel(1);
		let connection = database.connect().await?;
		let owned_path = path.clone();
		let token = Cancellation::default();
		let child = token.clone();
		tokio::task::LocalSet::new()
			.run_until(async {
				let mut actor = tokio::task::spawn_local(async move {
					owned(
						connection,
						key(1),
						&owned_path,
						child,
						&Hooks {
							before_commit: Some(ready),
							..Default::default()
						},
					)
					.await
				});
				tokio::time::timeout(Duration::from_secs(10), wait.recv())
					.await?
					.context("writer did not reach commit barrier")?;
				ensure!(
					state(&mut db).await? == before,
					"observer saw partial canonical/progress publication"
				);
				if abort {
					actor.abort();
					ensure!(
						actor.await.err().is_some_and(|e| e.is_cancelled()),
						"task did not abort"
					);
				} else {
					token.cancel();
					let error = tokio::time::timeout(Duration::from_secs(2), &mut actor)
						.await??
						.err()
						.context("token cancellation succeeded")?;
					ensure!(
						error.to_string().contains("cancelled"),
						"wrong cancellation cause"
					);
				}
				Ok::<_, anyhow::Error>(())
			})
			.await?;
		cleanup(&mut db).await?;
		ensure!(
			state(&mut db).await? == before,
			"aborted/token write escaped rollback"
		);
	}
	// Commit wins, but report is cancelled: retry must skip the bound DB truth.
	let error = owned(
		database.connect().await?,
		key(1),
		&path,
		Cancellation::default(),
		&Hooks {
			cancel_after_commit: true,
			..Default::default()
		},
	)
	.await
	.err()
	.context("commit/report cancellation succeeded")?;
	ensure!(
		error.to_string().contains("cancelled"),
		"wrong postcommit error"
	);
	cleanup(&mut db).await?;
	let committed = state(&mut db).await?;
	ensure!(committed != before, "winning DB commit lost");
	ensure!(
		matches!(
			invoke(&database, 1, &path).await?,
			ConversionReport::Skipped { .. }
		),
		"postcommit retry duplicated conversion"
	);
	ensure!(state(&mut db).await? == committed, "skip wrote again");
	// Actual token against blocked MARKET, retaining the previous marker/data.
	sqlx::query("UPDATE edda_galaxy_v1.conversion_progress SET conversion_binding=NULL")
		.execute(&mut db)
		.await?;
	let prior = state(&mut db).await?;
	let mut blocker = database.connect().await?;
	let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut blocker)
		.await?;
	let mut held = blocker.begin().await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(MARKET_ADVISORY_LOCK)
		.execute(&mut *held)
		.await?;
	let mut connection = database.connect().await?;
	sqlx::query("SET lock_timeout=0")
		.execute(&mut connection)
		.await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut connection)
		.await?;
	let token = Cancellation::default();
	let child = token.clone();
	let owned_path = path.clone();
	tokio::task::LocalSet::new()
		.run_until(async {
			let mut actor = tokio::task::spawn_local(async move {
				convert_one(connection, key(1), owned_path, child).await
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
			let error = tokio::time::timeout(Duration::from_secs(2), &mut actor)
				.await??
				.err()
				.context("blocked token returned success")?;
			ensure!(
				error.to_string().contains("cancelled"),
				"wrong blocked cancellation"
			);
			ensure!(
				state(&mut db).await? == prior,
				"blocked cancellation published state"
			);
			Ok::<_, anyhow::Error>(())
		})
		.await?;
	held.rollback().await?;
	cleanup(&mut db).await?;
	ensure!(
		state(&mut db).await? == prior,
		"disconnected pending work committed"
	);
	converted(invoke(&database, 1, &path).await?)?;
	cleanup(&mut db).await?;
	pg.assert_storage_bound()?;
	Ok(())
}
