//! Equivalence and statement counts against the pre-batching SQL path.
use super::*;
use std::sync::{Arc, Mutex};

async fn ingest_spansh_chunk_rowwise(
	db: &mut PgConnection,
	systems: &[Value],
	artifact: &str,
) -> Result<IngestReport> {
	let latest = latest_observation_time(SystemTime::now().into());
	ensure!(
		!systems.is_empty() && systems.len() <= 64,
		"chunk requires 1..64 systems"
	);
	let raw = serde_json::to_vec(systems)?;
	ensure!(
		raw.len() <= MIB || (systems.len() == 1 && raw.len() <= 16 * MIB),
		"baseline input chunk exceeds byte bound"
	);
	let mut sorted = BTreeMap::new();
	for system in systems {
		ensure!(
			sorted.insert(id(&system["id64"])?, system).is_none(),
			"duplicate system in chunk"
		);
	}
	let mut tx = db.begin().await?;
	// Baseline writers share a short transaction lock; EDDN overlays are independent.
	// It also serializes chunk ref changes and maintenance with winner selection.
	sqlx::query("SELECT pg_advisory_xact_lock(3671360037)")
		.execute(&mut *tx)
		.await?;
	let mut records = Vec::new();
	let mut addresses = Vec::new();
	let mut patches = Vec::new();
	let mut old_chunks = BTreeMap::<String, i32>::new();
	let mut changed = false;
	for (address, system) in sorted {
		// Project the actual observation, never stamp inherited old fields fresh.
		patches.extend(spansh_patches(system)?);
		let time = source_time(system)?;
		if beyond_tolerance(&time, &latest) {
			continue;
		}
		let old = record(&mut tx, &address).await?;
		let before = old.as_ref().map(serde_json::to_value).transpose()?;
		let mut merged = old.unwrap_or_default();
		reconcile(
			&mut merged.system,
			system,
			&mut merged.stamps,
			"",
			&time,
			artifact,
			&latest,
		)?;
		changed |= before.as_ref() != Some(&serde_json::to_value(&merged)?);
		if let Some(chunk) = sqlx::query_scalar::<_, String>(
			"SELECT chunk FROM edda_galaxy.baseline_system WHERE address=$1",
		)
		.bind(&address)
		.fetch_optional(&mut *tx)
		.await?
		{
			*old_chunks.entry(chunk).or_default() += 1;
		}
		addresses.push(address);
		records.push(merged);
	}
	let mut report = apply_rowwise(&mut tx, "live", patches, artifact, &latest).await?;
	if !changed {
		measure(Phase::Commit, tx.commit(), |_| 0).await?;
		return Ok(report);
	}
	// A replay has no raw storage churn. Field times can change without data
	// changing, so compare complete encoded records against the existing chunks.
	let digest = measure(
		Phase::BaselineChunk,
		store(&mut tx, &records),
		|(_, rows)| *rows,
	)
	.await?
	.0;
	for (ordinal, address) in addresses.iter().enumerate() {
		measure(Phase::BaselineSystem, sqlx::query("INSERT INTO edda_galaxy.baseline_system(address,chunk,ordinal) VALUES($1,$2,$3) ON CONFLICT(address) DO UPDATE SET chunk=excluded.chunk,ordinal=excluded.ordinal")
			.bind(address).bind(&digest).bind(ordinal as i32).execute(&mut *tx), sqlx::postgres::PgQueryResult::rows_affected).await?;
	}
	*old_chunks.entry(digest).or_default() -= addresses.len() as i32;
	for (chunk, decrement) in old_chunks {
		if decrement != 0 {
			sqlx::query("UPDATE edda_galaxy.baseline_chunk SET refs=refs-$2 WHERE hash=$1")
				.bind(chunk)
				.bind(decrement)
				.execute(&mut *tx)
				.await?;
		}
	}
	sqlx::query("DELETE FROM edda_galaxy.baseline_chunk WHERE hash IN (SELECT hash FROM edda_galaxy.baseline_chunk WHERE refs=0 ORDER BY hash LIMIT 100)").execute(&mut *tx).await?;
	measure(
		Phase::BaselineMaintenance,
		compact_fragments_rowwise(&mut tx, 2),
		|rows| *rows as u64,
	)
	.await?;
	if changed {
		report.classification = "applied";
		report.applied += addresses.len() as u64;
		report.ignored = false;
		report.duplicate = false;
	}
	measure(Phase::Commit, tx.commit(), |_| 0).await?;
	Ok(report)
}
async fn compact_fragments_rowwise(db: &mut PgConnection, limit: i64) -> Result<usize> {
	let chunks:Vec<String>=sqlx::query_scalar("SELECT hash FROM edda_galaxy.baseline_chunk WHERE refs>0 AND refs<entries ORDER BY hash LIMIT $1").bind(limit).fetch_all(&mut *db).await?;
	let count = chunks.len();
	for old in chunks {
		let payload: Vec<u8> =
			sqlx::query_scalar("SELECT payload FROM edda_galaxy.baseline_chunk WHERE hash=$1")
				.bind(&old)
				.fetch_one(&mut *db)
				.await?;
		let decoded = decode(&payload)?;
		let addresses: Vec<String> = decoded
			.iter()
			.map(|r| id(&r.system["id64"]))
			.collect::<Result<_>>()?;
		let live: Vec<(String,i32)>=sqlx::query_as("SELECT address,ordinal FROM edda_galaxy.baseline_system WHERE address=ANY($2) AND chunk=$1 ORDER BY address")
			.bind(&old).bind(addresses).fetch_all(&mut *db).await?;
		let mut decoded: Vec<Option<Record>> = decoded.into_iter().map(Some).collect();
		let mut retained = Vec::new();
		for (_, ordinal) in &live {
			retained.push(
				decoded
					.get_mut(*ordinal as usize)
					.and_then(Option::take)
					.context("invalid live baseline ordinal")?,
			);
		}
		let new = store(db, &retained).await?.0;
		for (i, (address, _)) in live.iter().enumerate() {
			sqlx::query(
				"UPDATE edda_galaxy.baseline_system SET chunk=$2,ordinal=$3 WHERE address=$1",
			)
			.bind(address)
			.bind(&new)
			.bind(i as i32)
			.execute(&mut *db)
			.await?;
		}
		sqlx::query("UPDATE edda_galaxy.baseline_chunk SET refs=refs+$2 WHERE hash=$1")
			.bind(new)
			.bind(live.len() as i32)
			.execute(&mut *db)
			.await?;
		sqlx::query("DELETE FROM edda_galaxy.baseline_chunk WHERE hash=$1")
			.bind(old)
			.execute(&mut *db)
			.await?;
	}
	Ok(count)
}
async fn apply_rowwise(
	db: &mut PgConnection,
	world: &str,
	mut patches: Vec<Patch>,
	source: &str,
	latest: &str,
) -> Result<IngestReport> {
	let skipped_future_patches = skip_future_patches(&mut patches, latest);
	if patches.is_empty() {
		return Ok(IngestReport {
			skipped_future_patches,
			..ignored()
		});
	}
	// All writers lock entities in the same order. Stable ordering also covers
	// repeated station entries in nested provider exports.
	patches.sort_by(|a, b| (a.kind, &a.key, &a.time).cmp(&(b.kind, &b.key, &b.time)));
	let identity = json!({"world":world,"patches":patches.iter().map(|p| json!([p.kind,p.key,p.time,p.data])).collect::<Vec<_>>()});
	let digest = hash(&identity);
	let time = patches
		.iter()
		.map(|p| p.time.as_str())
		.max()
		.context("empty observation")?;
	let mut tx = db.begin().await?;
	let inserted = measure(
		Phase::EvidenceInsert,
		sqlx::query("INSERT INTO edda_galaxy.evidence(hash,observed_at,source) VALUES($1,$2::text::timestamptz,$3) ON CONFLICT DO NOTHING")
			.bind(&digest).bind(time).bind(source).execute(&mut *tx),
		sqlx::postgres::PgQueryResult::rows_affected,
	).await?.rows_affected();
	if inserted == 0 {
		measure(Phase::Commit, tx.commit(), |_| 0).await?;
		return Ok(IngestReport {
			classification: "duplicate",
			applied: 0,
			skipped_future_patches,
			duplicate: true,
			ignored: false,
		});
	}
	let mut applied = 0;
	let mut ref_deltas: BTreeMap<String, i64> = BTreeMap::new();
	for p in patches {
		measure(
			Phase::EntityUpsert,
			sqlx::query(
				"INSERT INTO edda_galaxy.entity(world,kind,key) VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
			)
			.bind(world)
			.bind(p.kind)
			.bind(&p.key)
			.execute(&mut *tx),
			sqlx::postgres::PgQueryResult::rows_affected,
		)
		.await?;
		let row = measure(Phase::EntityLock, sqlx::query("SELECT data,provenance FROM edda_galaxy.entity WHERE world=$1 AND kind=$2 AND key=$3 FOR UPDATE").bind(world).bind(p.kind).bind(&p.key).fetch_one(&mut *tx), |_| 1).await?;
		let mut data: Value = row.get(0);
		let mut provenance = expand_provenance(&row.get::<Value, _>(1), &data)?;
		let old_refs = refs(&provenance);
		let changed = merge(
			&mut data,
			&mut provenance,
			&p.data,
			&p.time,
			&digest,
			source,
		);
		if changed > 0 {
			let new_refs = refs(&provenance);
			for h in old_refs.difference(&new_refs) {
				*ref_deltas.entry(h.clone()).or_default() -= 1;
			}
			for h in new_refs.difference(&old_refs) {
				*ref_deltas.entry(h.clone()).or_default() += 1;
			}
			measure(
				Phase::EntityUpsert,
				sqlx::query(
					"UPDATE edda_galaxy.entity SET data=$4,provenance=$5 WHERE world=$1 AND kind=$2 AND key=$3",
				)
				.bind(world)
				.bind(p.kind)
				.bind(&p.key)
				.bind(&data)
				.bind(compact_provenance(&provenance))
				.execute(&mut *tx),
				sqlx::postgres::PgQueryResult::rows_affected,
			)
			.await?;
			applied += changed;
		}
	}
	// Acquire shared evidence locks only after all entity locks, in hash order.
	// This prevents overlapping multi-entity inputs from reversing lock order.
	for (h, delta) in ref_deltas {
		if delta != 0 {
			measure(
				Phase::EvidenceRefs,
				sqlx::query("UPDATE edda_galaxy.evidence SET refs=refs+$2 WHERE hash=$1")
					.bind(h)
					.bind(delta)
					.execute(&mut *tx),
				sqlx::postgres::PgQueryResult::rows_affected,
			)
			.await?;
		}
	}
	// Keep superseded evidence bounded in age with bounded work per ingestion.
	// SKIP LOCKED cannot remove evidence another writer is about to reference.
	measure(Phase::EvidencePrune, sqlx::query("DELETE FROM edda_galaxy.evidence WHERE hash IN (SELECT hash FROM edda_galaxy.evidence WHERE refs=0 AND received_at < now()-interval '30 days' ORDER BY received_at,hash LIMIT 100 FOR UPDATE SKIP LOCKED)").execute(&mut *tx), sqlx::postgres::PgQueryResult::rows_affected).await?;
	measure(Phase::Commit, tx.commit(), |_| 0).await?;
	Ok(IngestReport {
		classification: if applied > 0 { "applied" } else { "ignored" },
		applied,
		skipped_future_patches,
		duplicate: false,
		ignored: applied == 0,
	})
}
// Use scientific notation in one of two same-time station observations so
// the second merge must hash the first value as PostgreSQL stored it.
fn fixture_system(address: u64, day: u32) -> Value {
	let time = format!("2025-01-{day:02}T00:00:00Z");
	let docking: Value = serde_json::from_str("2.10e-3").unwrap();
	let station = json!({
		"id": address, "name":format!("Port {address}"), "type":"Coriolis Starport",
		"carrierDockingAccess":docking, "updateTime":time,
		"market":{"updateTime":time,"commodities":[{"name":"Gold","supply":day,"buyPrice":10}]},
	});
	let mut duplicate = station.clone();
	// Find a value whose hash is between the raw and stored numeric hashes.
	// This guarantees a different result if the later comparison skips JSONB normalization.
	let raw = hash(&docking);
	let stored = hash(&serde_json::from_str("0.00210").unwrap());
	duplicate["carrierDockingAccess"] = (0..1000)
		.map(|n| json!(n))
		.find(|v| {
			let candidate = hash(v);
			(raw < candidate) != (stored < candidate)
		})
		.expect("fixture hash between raw and stored versions");
	json!({
		"id64":address,"name":format!("System {address}"),"coords":{"x":address,"y":0,"z":0},
		"date":time,"stations":[station,duplicate],
		"bodies":[{"bodyId":1,"name":"A 1","updateTime":time}],
	})
}

async fn test_database(pg: &IsolatedPostgres) -> Result<PgConnection> {
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	// The original and batched calls run separately. Fix the database-generated
	// receipt time so the comparison includes that column as well.
	sqlx::query("ALTER TABLE edda_galaxy.evidence ALTER COLUMN received_at SET DEFAULT '2025-01-01T00:00:00Z'::timestamptz")
		.execute(&mut db)
		.await?;
	Ok(db)
}

async fn snapshot(db: &mut PgConnection) -> Result<Vec<Vec<String>>> {
	let mut tables = Vec::new();
	for (table, order) in [
		("entity", "world,kind,key"),
		("evidence", "hash"),
		("baseline_system", "address"),
		("baseline_chunk", "hash"),
	] {
		// PostgreSQL's text includes JSONB numeric spellings and exact gzip bytes.
		tables.push(
			sqlx::query_scalar(&format!(
				"SELECT row_to_json(t)::text FROM edda_galaxy.{table} t ORDER BY {order}"
			))
			.fetch_all(&mut *db)
			.await?,
		);
	}
	Ok(tables)
}

async fn count_statements<T>(
	pg: &IsolatedPostgres,
	db: &mut PgConnection,
	run: impl AsyncFnOnce(&mut PgConnection) -> Result<T>,
) -> Result<(T, usize)> {
	let path = pg.root().join("postgres.log");
	sqlx::raw_sql("SET log_parameter_max_length=0; SET log_statement='all'")
		.execute(&mut *db)
		.await?;
	let offset = std::fs::metadata(&path)?.len() as usize;
	let result = run(db).await?;
	let log = std::fs::read_to_string(path)?;
	sqlx::query("SET log_statement='none'").execute(db).await?;
	let count = log[offset..]
		.lines()
		.filter(|line| line.contains("LOG:  execute ") || line.contains("LOG:  statement: "))
		.count();
	ensure!(count > 0, "missing statement log");
	Ok((result, count))
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL equivalence and SQL statement proof"]
async fn batched_ingestion_equivalence() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut batched_counts = Vec::new();
	for size in [2, 64] {
		let mut old = test_database(&pg).await?;
		let mut new = test_database(&pg).await?;
		let first: Vec<_> = (1..=size).map(|n| fixture_system(n, 1)).collect();
		let second: Vec<_> = (size + 1..=2 * size)
			.map(|n| fixture_system(n, 1))
			.collect();
		let updated: Vec<_> = (1..=size / 2)
			.chain(size + 1..=size + size / 2)
			.map(|n| fixture_system(n, 2))
			.collect();
		let mut counts = Vec::new();
		for (label, input, source) in [
			("fresh", &first, "fixture-a"),
			("replay", &first, "fixture-a"),
			("second chunk", &second, "fixture-b"),
			("update and compact two old chunks", &updated, "fixture-c"),
		] {
			let (before, rowwise) = count_statements(&pg, &mut old, async |db| {
				ingest_spansh_chunk_rowwise(db, input, source).await
			})
			.await?;
			let phase_rows = Arc::new(Mutex::new(Vec::new()));
			let observed = phase_rows.clone();
			let (after, batched) = count_statements(&pg, &mut new, async |db| {
				write_timing::observe(
					Box::new(move |event| {
						if let Some((phase, _, rows, failed)) = event {
							assert!(!failed);
							observed.lock().unwrap().push((phase.name(), rows));
						}
					}),
					ingest_spansh_chunk(db, input, source),
				)
				.await
			})
			.await?;
			if label == "fresh" {
				assert_eq!(
					*phase_rows.lock().unwrap(),
					[
						("evidence_insert", 1),
						("entity_upsert", 2 * size),
						("entity_lock", 2 * size),
						("entity_upsert", 2 * size),
						("evidence_refs", 1),
						("evidence_prune", 0),
						("commit", 0),
						("baseline_chunk", 1),
						("baseline_system", size),
						("baseline_maintenance", 0),
						("commit", 0),
					],
				);
			}
			assert_eq!(
				serde_json::to_value(before)?,
				serde_json::to_value(after)?,
				"{label}"
			);
			assert!(
				rowwise > batched,
				"{label} statements row-wise={rowwise} batched={batched}"
			);
			assert_eq!(
				snapshot(&mut old).await?,
				snapshot(&mut new).await?,
				"{label}"
			);
			eprintln!("{size} systems, {label}: {rowwise} -> {batched} statements");
			counts.push(batched);
		}
		batched_counts.push(counts);
		let envelope = json!({
			"$schemaRef":"https://eddn.edcd.io/schemas/journal/1", "header":{"gameversion":"4.0"},
			"message":{"event":"Scan","timestamp":"2025-01-03T00:00:00Z","StarSystem":"System 1",
				"StarPos":[1,0,0],"SystemAddress":1,"BodyID":1,"BodyName":"A 1","Landable":true,
				"MarketID":1,"StationName":"New Port"}
		});
		let latest = latest_observation_time(SystemTime::now().into());
		let before = apply_rowwise(
			&mut old,
			world(&envelope),
			eddn_patches(&envelope)?,
			"fixture-eddn",
			&latest,
		)
		.await?;
		let after = ingest_eddn(&mut new, &envelope, "fixture-eddn").await?;
		assert_eq!(serde_json::to_value(before)?, serde_json::to_value(after)?);
		assert_eq!(snapshot(&mut old).await?, snapshot(&mut new).await?, "EDDN");
		assert!(
			ingest_eddn(&mut new, &envelope, "fixture-eddn")
				.await?
				.duplicate
		);
		let snapshot_before_rollback = snapshot(&mut new).await?;
		let mut outer = new.begin().await?;
		assert!(
			ingest_spansh_chunk(&mut outer, &[fixture_system(200, 1)], "new-in-savepoint")
				.await?
				.applied
				> 0
		);
		outer.rollback().await?;
		assert_eq!(snapshot(&mut new).await?, snapshot_before_rollback);
	}
	assert_eq!(batched_counts[0], batched_counts[1]);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL maintenance privilege proof"]
async fn compact_baseline_with_membership_update_grant() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = test_database(&pg).await?;
	ingest_spansh_chunk(
		&mut db,
		&[fixture_system(1, 1), fixture_system(2, 1)],
		"fixture",
	)
	.await?;
	// Leave address 2 at its original ordinal in a partially referenced chunk.
	sqlx::raw_sql(
		"DELETE FROM edda_galaxy.baseline_system WHERE address='1';
		 UPDATE edda_galaxy.baseline_chunk SET refs=1;
		 CREATE ROLE compact_fixture;
		 GRANT USAGE ON SCHEMA edda_galaxy TO compact_fixture;
		 GRANT SELECT, INSERT, UPDATE, DELETE ON edda_galaxy.baseline_chunk TO compact_fixture;
		 GRANT SELECT, UPDATE ON edda_galaxy.baseline_system TO compact_fixture;",
	)
	.execute(&mut db)
	.await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL ROLE compact_fixture")
		.execute(&mut *tx)
		.await?;
	let can_insert: bool =
		sqlx::query_scalar("SELECT has_table_privilege('edda_galaxy.baseline_system','INSERT')")
			.fetch_one(&mut *tx)
			.await?;
	assert!(!can_insert);
	assert_eq!(compact_baseline(&mut tx, 1, false).await?["repacked"], 1);
	tx.commit().await?;
	let membership: Vec<(String, i32, i32, i32)> = sqlx::query_as(
		"SELECT s.address,s.ordinal,c.entries,c.refs
		 FROM edda_galaxy.baseline_system s JOIN edda_galaxy.baseline_chunk c ON c.hash=s.chunk",
	)
	.fetch_all(&mut db)
	.await?;
	assert_eq!(membership, [("2".into(), 0, 1, 1)]);
	assert_eq!(record(&mut db, "2").await?.unwrap().system["id64"], 2);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL timing fixture"]
async fn batched_ingestion_timing() -> Result<()> {
	use std::time::Instant;
	let mut pg = IsolatedPostgres::start().await?;
	let mut old = test_database(&pg).await?;
	let mut new = test_database(&pg).await?;
	let mut timings = [[Duration::ZERO; 2]; 3];
	for batch in 0..5 {
		let first = batch * 64 + 1;
		let initial: Vec<_> = (first..first + 64).map(|n| fixture_system(n, 1)).collect();
		let update: Vec<_> = (first..first + 64).map(|n| fixture_system(n, 2)).collect();
		for (stage, systems) in [&initial, &initial, &update].into_iter().enumerate() {
			let source = if stage == 2 { "fixture-b" } else { "fixture-a" };
			let start = Instant::now();
			ingest_spansh_chunk_rowwise(&mut old, systems, source).await?;
			let before = start.elapsed();
			let start = Instant::now();
			ingest_spansh_chunk(&mut new, systems, source).await?;
			if batch > 0 {
				timings[stage][0] += before;
				timings[stage][1] += start.elapsed();
			}
		}
	}
	for (stage, [before, after]) in ["fresh", "replay", "update"].into_iter().zip(timings) {
		eprintln!(
			"64 systems ({stage}), mean of 4 after warmup: {:?} -> {:?}",
			before / 4,
			after / 4
		);
	}
	assert_eq!(snapshot(&mut old).await?, snapshot(&mut new).await?);
	pg.stop().await?;
	Ok(())
}
