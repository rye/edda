use super::*;
use std::time::Duration;

fn input(id: u64, y: f64, date: &str, world: World) -> Result<CanonicalInput> {
	use sha2::{Digest, Sha256};
	let raw = format!(
		r#"{{ "id64":{id}, "name":"Synthetic {id}", "coords":{{"x":0,"y":{y},"z":0}}, "date":"{date}", "bodies":[], "probeData":{{"text":"keep","number":1.234567890123456789e-20}} }}"#
	);
	spansh_record_with_raw_digest(
		&serde_json::from_str(&raw)?,
		world,
		None,
		&format!("{:x}", Sha256::digest(raw.as_bytes())),
	)
}
async fn keys(db: &mut PgConnection) -> Result<i64> {
	Ok(
		sqlx::query_scalar("SELECT count(*) FROM edda_galaxy_v1.system_index")
			.fetch_one(db)
			.await?,
	)
}
async fn snapshot(db: &mut PgConnection, entries: &[&CanonicalInput]) -> Result<Vec<Value>> {
	let mut result = vec![];
	for input in entries {
		result.push(serde_json::to_value(read(db, input.directory.key).await?)?);
	}
	Ok(result)
}

#[tokio::test]
#[ignore = "explicit owned source-batch locking/reconciliation proof; 256 MiB/180 seconds"]
async fn source_batch_roots_precede_writes_and_rollback_together() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(180), proof()).await??;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit owned singleton index exception proof; 256 MiB/180 seconds"]
async fn singleton_index_exception_preserves_original_coordinates() -> Result<()> {
	tokio::time::timeout(Duration::from_secs(180), singleton_proof()).await??;
	Ok(())
}
async fn singleton_proof() -> Result<()> {
	use sha2::{Digest, Sha256};
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_tiered(&mut db).await?;
	// A valid underflowing original decimal keeps its exact evidence while the
	// finite directory coordinate is zero. The large value is not an indexed
	// display name (which has independent PostgreSQL index-row constraints).
	let raw = format!(
		r#"{{"id64":8,"name":"Exceptional","coords":{{"x":0.{}1,"y":0,"z":0}},"date":"2026-11-01 00:00:00"}}"#,
		"0".repeat(9 * 1024 * 1024)
	);
	let raw_digest = format!("{:x}", Sha256::digest(raw.as_bytes()));
	let (entry, evidence) = spansh_directory_with_raw_digest(
		&serde_json::from_str(&raw)?,
		World::Live,
		None,
		&raw_digest,
	)?;
	assert_eq!(entry.position_ly.x, 0.);
	assert!(evidence.source_coordinates.is_some());
	let inputs = [SourceWrite::Index(&entry, &evidence)];
	let bytes = encoded_bytes(&inputs, MAX_SYSTEM_BYTES)?;
	assert!(bytes > 8 * 1024 * 1024 && bytes < MAX_SYSTEM_BYTES);
	let mut tx = db.begin().await?;
	ingest_source_batch_tx(&mut tx, &inputs).await?;
	tx.commit().await?;
	let (stored, stamps) = directory(&mut db, entry.key)
		.await?
		.context("missing exceptional index")?;
	assert_eq!(semantic_hash(&stored)?, semantic_hash(&entry)?);
	assert_eq!(semantic_hash(&stamps)?, semantic_hash(&evidence)?);
	assert!(read(&mut db, entry.key).await?.unwrap().details.is_none());
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"proof":"singleton_index_exception","logical_source_write_bytes":bytes,"scalar_authority_guard":true,"original_coordinate_evidence_preserved":true,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn proof() -> Result<()> {
	let mut pg = edda_test_support::IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let scalar_database = pg.create_database().await?;
	let mut db = database.connect().await?;
	let mut observer = database.connect().await?;
	let mut locker = database.connect().await?;
	let mut scalar = scalar_database.connect().await?;
	migrate_tiered(&mut db).await?;
	migrate_tiered(&mut scalar).await?;
	let a = input(u64::MAX, 2048., "2026-10-18 00:00:00", World::Live)?;
	let b = input(0, -2048., "2026-10-18 00:00:00", World::Live)?;
	let moved = input(u64::MAX, 0., "2026-11-01 00:00:00", World::Live)?;
	let legacy = input(0, -2048., "2026-10-18 00:00:00", World::Legacy)?;
	let outside = spansh_record(
		&json!({"id64":3,"name":"Outside","coords":{"x":0,"y":0,"z":25900},"date":"2026-11-01 00:00:00","bodies":[]}),
		World::Live,
		None,
	)?;
	let inputs = [
		SourceWrite::Details(&a),
		SourceWrite::Index(&outside.directory, &outside.directory_evidence),
		SourceWrite::Details(&b),
		SourceWrite::Details(&moved),
		SourceWrite::Details(&legacy),
	];
	let mut tx = db.begin().await?;
	let reports = ingest_source_batch_tx(&mut tx, &inputs).await?;
	assert_eq!(
		reports.iter().map(|v| v.detail_written).collect::<Vec<_>>(),
		[true, false, true, true, true]
	);
	assert_eq!(keys(&mut observer).await?, 0);
	tx.commit().await?;
	let mut expected = moved.details.clone();
	expected
		.metadata
		.extensions
		.get_mut("spansh")
		.unwrap()
		.get_mut("probeData")
		.unwrap()
		.observations = vec![
		a.details.metadata.extensions["spansh"]["probeData"].observations[0].clone(),
		moved.details.metadata.extensions["spansh"]["probeData"].observations[0].clone(),
	];
	assert_eq!(
		serde_json::to_value(
			read(&mut observer, moved.directory.key)
				.await?
				.unwrap()
				.details
		)?,
		serde_json::to_value(Some(&expected))?
	);
	assert_eq!(
		serde_json::to_value(read(&mut observer, b.directory.key).await?.unwrap().details)?,
		serde_json::to_value(Some(&b.details))?
	);
	for input in &inputs {
		let (entry, evidence) = input.pair();
		if let Some(details) = input.details() {
			ingest_details(&mut scalar, details).await?;
		} else {
			ingest_index(&mut scalar, entry, evidence).await?;
		}
	}
	let entries = [&moved, &b, &legacy, &outside];
	assert_eq!(
		snapshot(&mut observer, &entries).await?,
		snapshot(&mut scalar, &entries).await?
	);
	let original = snapshot(&mut observer, &entries).await?;
	set_packed(
		&mut db,
		World::Live,
		Cell::root_for(b.directory.position_ly)?,
		false,
	)
	.await?;
	// An attempted second storage call in one outer source transaction is refused
	// before it can acquire a lower root after a previously held higher root.
	let mut tx = db.begin().await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(DIRECTORY_ADVISORY_LOCK)
		.execute(&mut *tx)
		.await?;
	assert!(ingest_source_batch_tx(&mut tx, &inputs).await.is_err());
	tx.rollback().await?;
	assert_eq!(snapshot(&mut observer, &entries).await?, original);
	let high = input(0, 4096., "2026-11-02 00:00:00", World::Live)?;
	let low = input(4, -4096., "2026-11-02 00:00:00", World::Live)?;
	let high_root = Cell::root_for(high.directory.position_ly)?;
	let low_root = Cell::root_for(low.directory.position_ly)?;
	let mut held = locker.begin().await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(high_root.root_lock(World::Live)?)
		.execute(&mut *held)
		.await?;
	let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut db)
		.await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL lock_timeout='2s'")
		.execute(&mut *tx)
		.await?;
	let reversed = [SourceWrite::Details(&high), SourceWrite::Details(&low)];
	let mut waiting = Box::pin(ingest_source_batch_tx(&mut tx, &reversed));
	tokio::select! { result=&mut waiting => anyhow::bail!("source writer bypassed held high root: {}",result.is_ok()), ()=tokio::time::sleep(Duration::from_millis(150))=>{} }
	let low_held:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_locks WHERE pid=$1 AND locktype='advisory' AND granted AND objsubid=1 AND ((classid::bigint<<32)|objid::bigint)=$2)").bind(pid).bind(low_root.root_lock(World::Live)?).fetch_one(&mut observer).await?;
	assert!(
		low_held,
		"root planning must lock signed low roots first despite high-first source order"
	);
	let cancelled: bool = sqlx::query_scalar("SELECT pg_cancel_backend($1)")
		.bind(pid)
		.fetch_one(&mut observer)
		.await?;
	assert!(cancelled);
	assert!(waiting.await.is_err());
	tx.rollback().await?;
	held.rollback().await?;
	assert_eq!(snapshot(&mut observer, &entries).await?, original);
	assert_eq!(keys(&mut observer).await?, 4);
	let mut tx = db.begin().await?;
	ingest_source_batch_tx(&mut tx, &reversed).await?;
	tx.commit().await?;
	assert_eq!(keys(&mut observer).await?, 5);
	assert_eq!(
		read(&mut observer, high.directory.key)
			.await?
			.unwrap()
			.position_ly
			.unwrap()
			.value
			.y,
		4096.
	);
	// A failure after an earlier record was applied rolls back the source
	// savepoint while retaining unrelated caller work and constraint modes.
	sqlx::raw_sql("CREATE FUNCTION public.fixture_source_fault() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.address='7' THEN RAISE EXCEPTION 'owned source batch fault'; END IF; RETURN NEW; END $$; CREATE TRIGGER fixture_source_fault BEFORE INSERT ON edda_galaxy_v1.system_index FOR EACH ROW EXECUTE FUNCTION public.fixture_source_fault(); CREATE TABLE public.source_marker(value integer)").execute(&mut db).await?;
	let good = input(6, 0., "2026-11-01 00:00:00", World::Live)?;
	let bad = input(7, 0., "2026-11-01 00:00:00", World::Live)?;
	let mut tx = db.begin().await?;
	sqlx::query("INSERT INTO public.source_marker VALUES(1)")
		.execute(&mut *tx)
		.await?;
	assert!(
		ingest_source_batch_tx(
			&mut tx,
			&[SourceWrite::Details(&good), SourceWrite::Details(&bad)]
		)
		.await
		.is_err()
	);
	let count: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM edda_galaxy_v1.system_index WHERE address IN('6','7')",
	)
	.fetch_one(&mut *tx)
	.await?;
	assert_eq!(count, 0);
	tx.commit().await?;
	let marker: i64 = sqlx::query_scalar("SELECT count(*) FROM public.source_marker")
		.fetch_one(&mut observer)
		.await?;
	assert_eq!(marker, 1);
	pg.assert_storage_bound()?;
	println!(
		"{}",
		json!({"proof":"source_batch_storage","source_order_and_scalar_equivalence":true,"world_and_u64":true,"sorted_roots_observed":true,"cancellation_and_mid_batch_rollback":true,"canonical_schema_unchanged":true,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})
	);
	db.close().await?;
	observer.close().await?;
	locker.close().await?;
	scalar.close().await?;
	pg.stop().await?;
	Ok(())
}
