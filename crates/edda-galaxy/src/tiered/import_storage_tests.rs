use super::*;
use edda_test_support::IsolatedPostgres;
use std::time::{Duration, Instant};

type Pair = (DirectoryEntry, DirectoryEvidence);
fn raw(id: u64, x: f64, date: &str) -> Value {
	json!({"id64":id,"name":format!("Synthetic {id}"),"coords":{"x":x,"y":0,"z":0},"date":date,"bodies":[]})
}
fn pair(id: u64, x: f64, date: &str) -> Result<Pair> {
	spansh_directory(&raw(id, x, date), World::Live, None)
}
async fn marker(db: &mut PgConnection) -> Result<i32> {
	Ok(
		sqlx::query_scalar("SELECT checkpoint FROM public.s2_checkpoint")
			.fetch_one(db)
			.await?,
	)
}
async fn snapshot(db: &mut PgConnection, entries: &[Pair]) -> Result<Value> {
	let mut result = Vec::new();
	for (e, _) in entries {
		result.push(serde_json::to_value(directory(db, e.key).await?)?);
	}
	Ok(Value::Array(result))
}

#[tokio::test]
#[ignore = "explicit owned synthetic PostgreSQL S2 composition/bulk proof; 256 MiB/180 seconds"]
async fn import_transaction_composition_and_bulk_index() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(180), proof()).await??;
	Ok(())
}
async fn proof() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let mut observer = database.connect().await?;
	migrate_tiered(&mut db).await?;
	sqlx::raw_sql("CREATE TABLE public.s2_checkpoint(checkpoint integer NOT NULL); INSERT INTO public.s2_checkpoint VALUES(0)").execute(&mut db).await?;
	let f: Value = serde_json::from_str(include_str!(
		"../../../edda-galaxy-contract/tests/fixtures/semantic-roundtrip.json"
	))?;
	let input = spansh_record(&f["inputs"][0], World::Live, None)?;
	let indexed = pair(10, 2048., "2026-11-01 00:00:00")?;
	// Released child savepoints remain invisible until the outer commit, and all
	// three components (checkpoint, index, retained details) roll back together.
	for commit in [false, true] {
		let mut outer = db.begin().await?;
		sqlx::query("UPDATE public.s2_checkpoint SET checkpoint=1")
			.execute(&mut *outer)
			.await?;
		ingest_index_tx(&mut outer, &indexed.0, &indexed.1).await?;
		let report = ingest_details_tx(&mut outer, &input).await?;
		assert!(report.details_retained);
		assert!(!report.pending_commerce.is_empty());
		assert_eq!(marker(&mut observer).await?, 0);
		assert!(
			directory(&mut observer, input.directory.key)
				.await?
				.is_none()
		);
		assert!(directory(&mut observer, indexed.0.key).await?.is_none());
		// Existing connection-taking APIs still refuse SQLx-owned outer work.
		assert!(
			ingest_index(&mut outer, &indexed.0, &indexed.1)
				.await
				.is_err()
		);
		assert!(ingest_details(&mut outer, &input).await.is_err());
		if commit {
			outer.commit().await?;
		} else {
			outer.rollback().await?;
		}
		assert_eq!(marker(&mut observer).await?, i32::from(commit));
		assert_eq!(
			directory(&mut observer, input.directory.key)
				.await?
				.is_some(),
			commit
		);
		assert_eq!(
			directory(&mut observer, indexed.0.key).await?.is_some(),
			commit
		);
	}
	assert!(membership(&mut observer, indexed.0.key).await?.is_none());
	assert_eq!(
		semantic_hash(
			read(&mut observer, input.directory.key)
				.await?
				.unwrap()
				.details
				.as_ref()
				.unwrap()
		)?,
		semantic_hash(&input.details)?
	);
	// Preserve an outer caller's deferred constraint mode, including unrelated
	// queued FKs, after the guard's successful SET CONSTRAINTS validation probe.
	sqlx::raw_sql("CREATE TABLE public.s2_parent(id integer PRIMARY KEY); CREATE TABLE public.s2_child(id integer REFERENCES public.s2_parent DEFERRABLE INITIALLY DEFERRED)").execute(&mut db).await?;
	let mut outer = db.begin().await?;
	ingest_index_tx(&mut outer, &indexed.0, &indexed.1).await?;
	sqlx::query("INSERT INTO public.s2_child VALUES(1)")
		.execute(&mut *outer)
		.await?;
	sqlx::query("INSERT INTO public.s2_parent VALUES(1)")
		.execute(&mut *outer)
		.await?;
	outer.rollback().await?;
	// Literal untracked BEGIN remains refused, never committed accidentally.
	sqlx::raw_sql("BEGIN").execute(&mut db).await?;
	assert!(ingest_index(&mut db, &indexed.0, &indexed.1).await.is_err());
	sqlx::raw_sql("ROLLBACK").execute(&mut db).await?;
	pg.assert_storage_bound()?;

	// Duplicates/conflicting values: compare all source permutations to both the
	// shared reducer and scalar typed writer. Rollbacks keep identities all-new.
	let mut variants = [
		pair(20, -2048., "2026-10-18 00:00:00")?,
		pair(20, 1024., "2026-11-01 00:00:00")?,
		pair(20, 3072., "2026-11-01 00:00:00")?,
	];
	variants[2].0.name = "Equal time alternate".into();
	for order in [
		[0, 1, 2],
		[0, 2, 1],
		[1, 0, 2],
		[1, 2, 0],
		[2, 0, 1],
		[2, 1, 0],
	] {
		let entries: Vec<_> = order.into_iter().map(|i| variants[i].clone()).collect();
		let (mut expected, mut evidence) = entries[0].clone();
		for (entry, stamp) in &entries[1..] {
			merge::directory(&mut expected, &mut evidence, entry, stamp)?;
		}
		let mut tx = db.begin().await?;
		for (entry, stamp) in &entries {
			ingest_index_tx(&mut tx, entry, stamp).await?;
		}
		let normal = snapshot(&mut tx, &entries[..1]).await?;
		assert_eq!(normal, json!([[expected, evidence]]));
		tx.rollback().await?;
		let mut tx = db.begin().await?;
		ingest_index_batch_tx(&mut tx, &entries).await?;
		assert_eq!(snapshot(&mut tx, &entries[..1]).await?, normal);
		tx.rollback().await?;
		// Across batches in one importer transaction, including delayed replay.
		let mut tx = db.begin().await?;
		for entry in &entries {
			ingest_index_batch_tx(&mut tx, std::slice::from_ref(entry)).await?;
		}
		ingest_index_batch_tx(&mut tx, &entries).await?;
		assert_eq!(snapshot(&mut tx, &entries[..1]).await?, normal);
		tx.rollback().await?;
	}
	// Repeated/conflicting IDs also reconcile across durable batch commits.
	let durable = vec![
		pair(40, -1024., "2026-10-18 00:00:00")?,
		pair(40, 2048., "2026-11-01 00:00:00")?,
		pair(40, 4096., "2026-10-19 00:00:00")?,
	];
	let (mut expected, mut stamps) = durable[0].clone();
	for (entry, evidence) in &durable {
		merge::directory(&mut expected, &mut stamps, entry, evidence)?;
		let mut tx = db.begin().await?;
		ingest_index_batch_tx(&mut tx, &[(entry.clone(), evidence.clone())]).await?;
		tx.commit().await?;
	}
	assert_eq!(
		snapshot(&mut observer, &durable[..1]).await?,
		json!([[expected, stamps]])
	);

	// Mixed descriptors, scopes, precision, exceptions and world-scoped u64 IDs.
	let mut mixed = Vec::new();
	for (index, w) in [World::Live, World::Legacy, World::Unknown]
		.into_iter()
		.enumerate()
	{
		let mut value = raw(u64::MAX, 0., "2026-11-01 00:00:00");
		value["coords"]["x"] = serde_json::from_str("0.12345678901234567890123456789")?;
		let artifact = "a".repeat(64);
		let mut p =
			spansh_directory_with_raw_digest(&value, w, Some(&artifact), &format!("{index:064x}"))?;
		if w == World::Live {
			p.0.key.address = SystemAddress::new(30);
		}
		mixed.push(p);
	}
	mixed.push(pair(31, 10., "2026-11-01 00:00:00")?);
	mixed[3].1.position.observed_at = None;
	let mut tx = db.begin().await?;
	for (entry, stamp) in &mixed {
		ingest_index_tx(&mut tx, entry, stamp).await?;
	}
	let normal = snapshot(&mut tx, &mixed).await?;
	tx.rollback().await?;
	let mut tx = db.begin().await?;
	ingest_index_batch_tx(&mut tx, &mixed).await?;
	assert_eq!(snapshot(&mut tx, &mixed).await?, normal);
	for (entry, _) in &mixed {
		assert!(membership(&mut tx, entry.key).await?.is_none());
	}
	tx.commit().await?;
	// Retained tree: batch normal path moves it, then stale geometry cannot move
	// it back or discard any retained tree/metadata/unsigned identity evidence.
	let mut moved_raw = f["inputs"][0].clone();
	moved_raw["coords"]["x"] = json!(-2048);
	moved_raw["date"] = json!("2026-11-03 00:00:00");
	let moved = spansh_directory(&moved_raw, World::Live, None)?;
	let stale = (input.directory.clone(), input.directory_evidence.clone());
	let mut tx = db.begin().await?;
	ingest_index_batch_tx(&mut tx, &[moved.clone(), stale.clone()]).await?;
	assert!(
		membership(&mut tx, input.directory.key)
			.await?
			.unwrap()
			.contains(moved.0.position_ly)?
	);
	assert_eq!(
		semantic_hash(&details(&mut tx, input.directory.key).await?.unwrap())?,
		semantic_hash(&input.details)?
	);
	tx.commit().await?;
	let retained = read(&mut observer, input.directory.key).await?.unwrap();
	assert_eq!(retained.position_ly.unwrap().value.x, -2048.);
	assert_eq!(
		semantic_hash(retained.details.as_ref().unwrap())?,
		semantic_hash(&input.details)?
	);
	pg.assert_storage_bound()?;

	// A fast-path evidence fault occurs after descriptor/index replacement;
	// its complete batch savepoint rolls back, preserving earlier outer work.
	sqlx::raw_sql("CREATE FUNCTION public.s2_fault() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.address='51' THEN RAISE EXCEPTION 'synthetic S2 fault'; END IF; RETURN NEW; END $$; CREATE TRIGGER s2_fault BEFORE INSERT ON edda_galaxy_v1.directory_evidence FOR EACH ROW EXECUTE FUNCTION public.s2_fault()")
		.execute(&mut db).await?;
	let fault = vec![
		pair(50, 0., "2026-11-01 00:00:00")?,
		pair(51, 0., "2026-11-01 00:00:00")?,
	];
	let mut tx = db.begin().await?;
	sqlx::query("UPDATE public.s2_checkpoint SET checkpoint=2")
		.execute(&mut *tx)
		.await?;
	assert!(ingest_index_batch_tx(&mut tx, &fault).await.is_err());
	assert!(directory(&mut tx, fault[0].0.key).await?.is_none());
	assert_eq!(marker(&mut tx).await?, 2);
	let mut failed_move = moved_raw.clone();
	failed_move["date"] = json!("2026-11-04 00:00:00");
	failed_move["coords"]["x"] = json!(4096);
	let failed_move = spansh_directory(&failed_move, World::Live, None)?;
	assert!(
		ingest_index_batch_tx(&mut tx, &[failed_move, fault[1].clone()])
			.await
			.is_err()
	);
	assert_eq!(
		directory(&mut tx, input.directory.key)
			.await?
			.unwrap()
			.0
			.position_ly
			.x,
		-2048.
	);
	assert_eq!(
		semantic_hash(&details(&mut tx, input.directory.key).await?.unwrap())?,
		semantic_hash(&input.details)?
	);
	tx.rollback().await?;
	sqlx::raw_sql(
		"DROP TRIGGER s2_fault ON edda_galaxy_v1.directory_evidence; DROP FUNCTION public.s2_fault()",
	)
	.execute(&mut db)
	.await?;

	// Cancellation after earlier nested canonical writes and checkpoint update.
	let mut locker = database.connect().await?;
	sqlx::query("SELECT pg_advisory_lock(6731899997)")
		.execute(&mut locker)
		.await?;
	sqlx::raw_sql("CREATE FUNCTION public.s2_wait() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.address='51' THEN PERFORM pg_advisory_xact_lock(6731899997); END IF; RETURN NEW; END $$; CREATE TRIGGER s2_wait BEFORE INSERT ON edda_galaxy_v1.directory_evidence FOR EACH ROW EXECUTE FUNCTION public.s2_wait()")
		.execute(&mut db).await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut db)
		.await?;
	let mut tx = db.begin().await?;
	sqlx::query("UPDATE public.s2_checkpoint SET checkpoint=3")
		.execute(&mut *tx)
		.await?;
	let mut changed = f["inputs"][1].clone();
	changed["population"] = json!(123);
	let changed = spansh_record(&changed, World::Live, None)?;
	ingest_details_tx(&mut tx, &changed).await?;
	let mut task = Box::pin(ingest_index_batch_tx(&mut tx, &fault));
	let waiting = tokio::select! {
		result=&mut task => anyhow::bail!("batch unexpectedly completed: {result:?}"),
		waiting=async {
			for _ in 0..100 {
				let waiting:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND wait_event='advisory')").bind(pid).fetch_one(&mut observer).await?;
				if waiting { return Ok::<_,anyhow::Error>(true); }
				tokio::time::sleep(Duration::from_millis(10)).await;
			}
			Ok(false)
		}=>waiting?,
	};
	assert!(waiting);
	assert_eq!(marker(&mut observer).await?, 1);
	assert_eq!(
		semantic_hash(
			read(&mut observer, input.directory.key)
				.await?
				.unwrap()
				.details
				.as_ref()
				.unwrap()
		)?,
		semantic_hash(&input.details)?
	);
	drop(task);
	sqlx::query("SELECT pg_advisory_unlock(6731899997)")
		.execute(&mut locker)
		.await?;
	assert!(directory(&mut tx, fault[0].0.key).await?.is_none());
	assert_eq!(marker(&mut tx).await?, 3);
	assert_eq!(
		details(&mut tx, input.directory.key)
			.await?
			.unwrap()
			.metadata
			.population
			.unwrap()
			.value,
		123
	);
	tx.rollback().await?;
	assert_eq!(marker(&mut observer).await?, 1);
	assert_eq!(
		semantic_hash(
			read(&mut observer, input.directory.key)
				.await?
				.unwrap()
				.details
				.as_ref()
				.unwrap()
		)?,
		semantic_hash(&input.details)?
	);
	sqlx::raw_sql(
		"DROP TRIGGER s2_wait ON edda_galaxy_v1.directory_evidence; DROP FUNCTION public.s2_wait()",
	)
	.execute(&mut db)
	.await?;
	pg.assert_storage_bound()?;

	// Bound refusal leaves caller's transaction usable and changes no rows.
	let one = pair(60, 0., "2026-11-01 00:00:00")?;
	let mut tx = db.begin().await?;
	assert!(ingest_index_batch_tx(&mut tx, &[]).await.is_err());
	assert!(
		ingest_index_batch_tx(&mut tx, &vec![one.clone(); 1025])
			.await
			.is_err()
	);
	let mut huge = one.clone();
	huge.0.name = "a".repeat(8 * 1024 * 1024);
	assert!(ingest_index_batch_tx(&mut tx, &[huge]).await.is_err());
	let mut invalid = one.clone();
	invalid.0.position_ly.x = f64::NAN;
	assert!(
		ingest_index_batch_tx(&mut tx, &[one.clone(), invalid])
			.await
			.is_err()
	);
	assert!(directory(&mut tx, one.0.key).await?.is_none());
	tx.rollback().await?;
	// Exactly 8 MiB is accepted, including array/pair/stamp overhead. One byte
	// more is refused before opening the batch's savepoint or writing any row.
	let mut exact = pair(61, 0., "2026-11-01 00:00:00")?;
	let mut support = exact.1.position.support.pop_first().unwrap();
	support.source_path = "/".into();
	exact.1.position.support.insert(support);
	let base = encoded_bytes(&[exact.clone()], 8 * 1024 * 1024)?;
	let mut support = exact.1.position.support.pop_first().unwrap();
	support
		.source_path
		.push_str(&"a".repeat(8 * 1024 * 1024 - base));
	exact.1.position.support.insert(support);
	assert_eq!(
		encoded_bytes(&[exact.clone()], 8 * 1024 * 1024)?,
		8 * 1024 * 1024
	);
	let mut tx = db.begin().await?;
	ingest_index_batch_tx(&mut tx, std::slice::from_ref(&exact)).await?;
	assert_eq!(
		snapshot(&mut tx, std::slice::from_ref(&exact)).await?,
		json!([[exact.0, exact.1]])
	);
	tx.rollback().await?;
	exact.0.name.push('x');
	let mut tx = db.begin().await?;
	assert!(ingest_index_batch_tx(&mut tx, &[exact]).await.is_err());
	tx.rollback().await?;
	pg.assert_storage_bound()?;

	// Diagnostics measure just these synthetic rows, not source capacity.
	for n in [100, 1000, 1024] {
		let entries: Vec<_> = (0..n)
			.map(|i| pair(10_000 + i as u64, i as f64 / 1024., "2026-11-01 00:00:00"))
			.collect::<Result<_>>()?;
		let mut tx = db.begin().await?;
		let start = Instant::now();
		for (entry, evidence) in &entries {
			ingest_index_tx(&mut tx, entry, evidence).await?;
		}
		let normal_ms = start.elapsed().as_secs_f64() * 1000.;
		let expected = snapshot(&mut tx, &entries).await?;
		tx.rollback().await?;
		pg.assert_storage_bound()?;
		let before = pg.allocated_footprint_bytes()?;
		let mut tx = db.begin().await?;
		let start = Instant::now();
		ingest_index_batch_tx(&mut tx, &entries).await?;
		let bulk_ms = start.elapsed().as_secs_f64() * 1000.;
		assert_eq!(snapshot(&mut tx, &entries).await?, expected);
		let allocated = pg.allocated_footprint_bytes()?;
		tx.rollback().await?;
		println!(
			"{}",
			json!({"diagnostic":"synthetic_index_only","rows":n,"normal_savepoint_ms":normal_ms,"bulk_savepoint_ms":bulk_ms,"allocated_before_bulk":before,"allocated_after_bulk":allocated,"not_a_forecast":true})
		);
		pg.assert_storage_bound()?;
	}
	let old: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.entity WHERE kind='system'")
			.fetch_one(&mut db)
			.await?;
	assert_eq!(old, 0);
	println!(
		"S2 synthetic composition proof: outer durability/rollback/cancellation, duplicate permutations, mixed descriptors/u64/world, retained moves, scalar/bulk equality; allocated={}",
		pg.allocated_footprint_bytes()?
	);
	observer.close().await?;
	locker.close().await?;
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
