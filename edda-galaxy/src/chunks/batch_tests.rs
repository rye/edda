//! Equivalence and statement counts against the pre-batching SQL path.
use super::*;
use std::sync::{Arc, Mutex};

#[expect(
	clippy::too_many_lines,
	reason = "the rowwise reference keeps the same transaction and report for the equivalence fixture"
)]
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
		"record input chunk exceeds byte bound"
	);
	let mut sorted = BTreeMap::new();
	for system in systems {
		ensure!(
			sorted.insert(id(&system["id64"])?, system).is_none(),
			"duplicate system in chunk"
		);
	}
	let mut tx = db.begin().await?;
	// Record writers share a short transaction lock; EDDN overlays are independent.
	// It also serializes chunk ref changes and maintenance with winner selection.
	sqlx::query("SELECT pg_advisory_xact_lock(3671360037)")
		.execute(&mut *tx)
		.await?;
	let mut records = Vec::new();
	let mut addresses = Vec::new();
	let mut patches = Vec::new();
	let mut old_chunks = BTreeMap::<String, i32>::new();
	let mut changed = false;
	let mut dropped_older_fields = 0;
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
		dropped_older_fields += reconcile(
			&mut merged.system,
			system,
			&mut merged.stamps,
			"",
			&time,
			artifact,
			&mut ReplayClock::new(&latest),
		)?;
		changed |= before.as_ref() != Some(&serde_json::to_value(&merged)?);
		if let Some(chunk) = sqlx::query_scalar::<_, String>(
			"SELECT chunk FROM edda_galaxy.system_record_location WHERE address=$1",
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
	if !changed {
		let mut report = apply_rowwise(&mut tx, "live", patches, artifact, &latest).await?;
		report.dropped_older_fields += dropped_older_fields;
		measure(Phase::Commit, tx.commit(), |()| 0).await?;
		return Ok(report);
	}
	// A replay has no raw storage churn. Field times can change without data
	// changing, so compare complete encoded records against the existing chunks.
	let digest = measure(Phase::RecordChunk, store(&mut tx, &records), |(_, rows)| {
		*rows
	})
	.await?
	.0;
	for (ordinal, address) in addresses.iter().enumerate() {
		measure(Phase::RecordLocation, sqlx::query("INSERT INTO edda_galaxy.system_record_location(address,chunk,ordinal) VALUES($1,$2,$3) ON CONFLICT(address) DO UPDATE SET chunk=excluded.chunk,ordinal=excluded.ordinal")
			.bind(address).bind(&digest).bind(i32::try_from(ordinal)?).execute(&mut *tx), sqlx::postgres::PgQueryResult::rows_affected).await?;
	}
	*old_chunks.entry(digest).or_default() -= i32::try_from(addresses.len())?;
	for (chunk, decrement) in old_chunks {
		if decrement != 0 {
			sqlx::query("UPDATE edda_galaxy.system_record_chunk SET refs=refs-$2 WHERE hash=$1")
				.bind(chunk)
				.bind(decrement)
				.execute(&mut *tx)
				.await?;
		}
	}
	sqlx::query("DELETE FROM edda_galaxy.system_record_chunk WHERE hash IN (SELECT hash FROM edda_galaxy.system_record_chunk WHERE refs=0 ORDER BY hash LIMIT 100)").execute(&mut *tx).await?;
	let mut retained = retained_station_patches(&records)?;
	measure(
		Phase::RecordMaintenance,
		compact_fragments_rowwise(&mut tx, 2, &mut retained),
		|rows| *rows as u64,
	)
	.await?;
	let patches = with_retained_patches(&patches, retained, artifact);
	let mut report = apply_rowwise(&mut tx, "live", patches, artifact, &latest).await?;
	report.dropped_older_fields += dropped_older_fields;
	report.classification = "applied";
	report.applied += addresses.len() as u64;
	report.ignored = false;
	report.duplicate = false;
	measure(Phase::Commit, tx.commit(), |()| 0).await?;
	Ok(report)
}
async fn compact_fragments_rowwise(
	db: &mut PgConnection,
	limit: i64,
	patches: &mut Vec<Patch>,
) -> Result<usize> {
	let chunks:Vec<String>=sqlx::query_scalar("SELECT hash FROM edda_galaxy.system_record_chunk WHERE refs>0 AND refs<entries ORDER BY hash LIMIT $1").bind(limit).fetch_all(&mut *db).await?;
	let count = chunks.len();
	for old in chunks {
		let payload: Vec<u8> =
			sqlx::query_scalar("SELECT payload FROM edda_galaxy.system_record_chunk WHERE hash=$1")
				.bind(&old)
				.fetch_one(&mut *db)
				.await?;
		let decoded = decode(&payload)?;
		let addresses: Vec<String> = decoded
			.iter()
			.map(|r| id(&r.system["id64"]))
			.collect::<Result<_>>()?;
		let live: Vec<(String,i32)>=sqlx::query_as("SELECT address,ordinal FROM edda_galaxy.system_record_location WHERE address=ANY($2) AND chunk=$1 ORDER BY address")
			.bind(&old).bind(addresses).fetch_all(&mut *db).await?;
		let mut decoded: Vec<Option<Record>> = decoded.into_iter().map(Some).collect();
		let mut retained = Vec::new();
		for (_, ordinal) in &live {
			retained.push(
				decoded
					.get_mut(usize::try_from(*ordinal).context("invalid live record ordinal")?)
					.and_then(Option::take)
					.context("invalid live record ordinal")?,
			);
		}
		patches.extend(retained_station_patches(&retained)?);
		let new = store(db, &retained).await?.0;
		for (i, (address, _)) in live.iter().enumerate() {
			sqlx::query(
				"UPDATE edda_galaxy.system_record_location SET chunk=$2,ordinal=$3 WHERE address=$1",
			)
			.bind(address)
			.bind(&new)
			.bind(i32::try_from(i)?)
			.execute(&mut *db)
			.await?;
		}
		sqlx::query("UPDATE edda_galaxy.system_record_chunk SET refs=refs+$2 WHERE hash=$1")
			.bind(new)
			.bind(i32::try_from(live.len())?)
			.execute(&mut *db)
			.await?;
		sqlx::query("DELETE FROM edda_galaxy.system_record_chunk WHERE hash=$1")
			.bind(old)
			.execute(&mut *db)
			.await?;
	}
	Ok(count)
}
#[expect(
	clippy::too_many_lines,
	reason = "the isolated comparison preserves the previous row-wise SQL transaction"
)]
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
			reason: (skipped_future_patches > 0).then_some("future_observation"),
			skipped_future_patches,
			..ignored()
		});
	}
	// All writers lock entities in the same order. Stable ordering also covers
	// repeated station entries in nested provider exports.
	patches.sort_by(|a, b| (a.kind, &a.key, &a.time).cmp(&(b.kind, &b.key, &b.time)));
	let ordered: Vec<_> = patches.iter().collect();
	let (receipt, retained) = receipts(world, &ordered, source, ApplyMode::Ingest(None))?;
	let mut tx = db.begin().await?;
	let duplicate = receipt.insert(&mut tx, source).await? == 0;
	if duplicate && retained.is_some() {
		patches.retain(|patch| patch.source.is_some());
	}
	if duplicate && retained.is_none() {
		measure(Phase::Commit, tx.commit(), |()| 0).await?;
		return Ok(IngestReport {
			classification: "duplicate",
			reason: None,
			applied: 0,
			skipped_future_patches,
			dropped_older_fields: 0,
			invalid_spansh_system_clocks: 0,
			stale_spansh_system_clocks: 0,
			identity_conflicts: Vec::new(),
			duplicate: true,
			ignored: false,
		});
	}
	let mut applied = 0;
	let mut dropped_older_fields = 0;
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
		let evidence = retained
			.as_ref()
			.filter(|_| p.source.is_some())
			.unwrap_or(&receipt);
		let (mut changed, dropped) = merge(
			p.kind,
			&mut data,
			&mut provenance,
			&p.data,
			&p.time,
			&evidence.digest,
			p.source.as_deref().unwrap_or(source),
		);
		if p.kind == "station" {
			changed += crate::stations::refresh_inference(&mut data, &mut provenance);
		}
		dropped_older_fields += dropped;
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
	if let Some(retained) = retained
		&& ref_deltas
			.get(&retained.digest)
			.is_some_and(|delta| *delta > 0)
	{
		retained.insert(&mut tx, RETAINED_STATION_EVIDENCE).await?;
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
	measure(Phase::Commit, tx.commit(), |()| 0).await?;
	Ok(IngestReport {
		classification: if applied > 0 { "applied" } else { "ignored" },
		reason: (applied == 0)
			.then(|| ignored_reason(dropped_older_fields, skipped_future_patches)),
		applied,
		skipped_future_patches,
		dropped_older_fields,
		invalid_spansh_system_clocks: 0,
		stale_spansh_system_clocks: 0,
		identity_conflicts: Vec::new(),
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
	fix_receipt_time(&mut db).await?;
	Ok(db)
}

async fn fix_receipt_time(db: &mut PgConnection) -> Result<()> {
	// The original and batched calls run separately. Fix the database-generated
	// receipt time so the comparison includes that column as well.
	sqlx::query("ALTER TABLE edda_galaxy.evidence ALTER COLUMN received_at SET DEFAULT '2025-01-01T00:00:00Z'::timestamptz")
		.execute(db)
		.await?;
	Ok(())
}

async fn snapshot(db: &mut PgConnection) -> Result<Vec<Vec<String>>> {
	let mut tables = Vec::new();
	for (table, order) in [
		("entity", "world,kind,key"),
		("evidence", "hash"),
		("system_record_location", "address"),
		("system_record_chunk", "hash"),
	] {
		// PostgreSQL's text includes JSONB numeric spellings and exact gzip bytes.
		tables.push(
			sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
				"SELECT row_to_json(t)::text FROM edda_galaxy.{table} t ORDER BY {order}"
			)))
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
	let offset = usize::try_from(std::fs::metadata(&path)?.len())?;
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
#[expect(
	clippy::too_many_lines,
	reason = "one isolated database fixture compares writes, replay, compaction, and statement counts"
)]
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
						("record_chunk", 1),
						("record_location", size),
						("record_maintenance", 0),
						("evidence_insert", 1),
						("entity_upsert", 2 * size),
						("entity_lock", 2 * size),
						("entity_upsert", 2 * size),
						("evidence_refs", 1),
						("evidence_prune", 0),
						("commit", 0),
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
async fn compact_records_with_membership_update_grant() -> Result<()> {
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
		"DELETE FROM edda_galaxy.system_record_location WHERE address='1';
		 UPDATE edda_galaxy.system_record_chunk SET refs=1;
		 UPDATE edda_galaxy.entity
		 SET data=data-'padInferredFromType',
		     provenance=jsonb_set(provenance,'{x}',(provenance->'x')-'padInferredFromType')
		 WHERE kind='station' AND key='2';
		 CREATE ROLE compact_fixture;
		 GRANT USAGE ON SCHEMA edda_galaxy TO compact_fixture;
		 GRANT SELECT, INSERT, UPDATE, DELETE ON edda_galaxy.system_record_chunk TO compact_fixture;
		 GRANT SELECT, UPDATE ON edda_galaxy.system_record_location TO compact_fixture;
		 GRANT SELECT, INSERT, UPDATE ON edda_galaxy.entity TO compact_fixture;
		 GRANT SELECT, INSERT, UPDATE ON edda_galaxy.evidence TO compact_fixture;
		 GRANT SELECT, INSERT, UPDATE ON edda_galaxy.body_signal TO compact_fixture;
		 GRANT SELECT, INSERT, UPDATE, DELETE ON edda_galaxy.body_value TO compact_fixture;",
	)
	.execute(&mut db)
	.await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL ROLE compact_fixture")
		.execute(&mut *tx)
		.await?;
	let can_insert: bool = sqlx::query_scalar(
		"SELECT has_table_privilege('edda_galaxy.system_record_location','INSERT')",
	)
	.fetch_one(&mut *tx)
	.await?;
	assert!(!can_insert);
	assert_eq!(compact_records(&mut tx, 1, false).await?["repacked"], 1);
	tx.commit().await?;
	let membership: Vec<(String, i32, i32, i32)> = sqlx::query_as(
		"SELECT s.address,s.ordinal,c.entries,c.refs
		 FROM edda_galaxy.system_record_location s JOIN edda_galaxy.system_record_chunk c ON c.hash=s.chunk",
	)
	.fetch_all(&mut db)
	.await?;
	assert_eq!(membership, [("2".into(), 0, 1, 1)]);
	assert_eq!(record(&mut db, "2").await?.unwrap().system["id64"], 2);
	let inferred: String = sqlx::query_scalar(
		"SELECT data->>'padInferredFromType' FROM edda_galaxy.entity
		 WHERE world='live' AND kind='station' AND key='2'",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(inferred, "large");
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

#[test]
fn lazy_record_hashing_matches_eager_ordering() -> Result<()> {
	let times = [
		"2025-01-01T00:00:00Z",
		"2025-01-02T00:00:00Z",
		"2025-01-03T00:00:00Z",
	];
	let numbers = ["1", "1.0000", "1e9999", "18446744073709551616", "2.10e-3"]
		.map(|n| serde_json::from_str::<Value>(n).unwrap());
	let mut seed = 122_u64;
	for n in 0..1024 {
		seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
		let prior = &numbers[usize::try_from(seed >> 32)? % numbers.len()];
		let new = &numbers[usize::try_from(seed >> 48)? % numbers.len()];
		let prior_time = times[n % times.len()];
		let time = times[(n / times.len()) % times.len()];
		let mut actual = Record {
			system: json!({"number":prior}),
			..Record::default()
		};
		if !n.is_multiple_of(5) {
			actual
				.stamps
				.insert("/number".into(), json!([prior_time, "old"]));
		}
		let mut expected = actual.clone();
		let previous_time = expected
			.stamps
			.get("/number")
			.and_then(|stamp| stamp[0].as_str())
			.unwrap_or("");
		if (time, hash(new)) > (previous_time, hash(prior)) {
			expected.system["number"].clone_from(new);
			expected
				.stamps
				.insert("/number".into(), json!([time, "new"]));
		}
		reconcile(
			&mut actual.system,
			&json!({"number":new}),
			&mut actual.stamps,
			"",
			time,
			"new",
			&mut ReplayClock::new(times[2]),
		)?;
		assert!(actual == expected, "case {n}");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable local PostgreSQL equivalence and writer timing"]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture compares the write paths and then exercises stale preparation"
)]
async fn prepared_record_equivalence_and_writer_timing() -> Result<()> {
	use std::time::{Duration, Instant};

	let inline_db = edda_test_support::TestDatabase::create().await?;
	let prepared_db = edda_test_support::TestDatabase::create().await?;
	let mut inline = inline_db.connect().await?;
	let mut writer = prepared_db.connect().await?;
	let mut reader = prepared_db.connect().await?;
	for db in [&mut inline, &mut writer] {
		migrate(db).await?;
		fix_receipt_time(db).await?;
	}

	// Compare real in-transaction calls in groups of four, excluding outer
	// commits and preparation. Each phase uses the same 32 synthetic chunks.
	let batches: Vec<Vec<Arc<[Value]>>> = [1, 1, 2]
		.into_iter()
		.map(|day| {
			(0..32)
				.map(|batch| {
					(1..=64)
						.map(|n| {
							let mut system = fixture_system(batch * 64 + n, day);
							system["precise"] = serde_json::from_str("21.051342000000002").unwrap();
							system
						})
						.collect::<Vec<_>>()
						.into()
				})
				.collect()
		})
		.collect();
	for (phase, batches) in ["fresh", "replay", "update"].into_iter().zip(batches) {
		let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
		let observed = Arc::clone(&hits);
		let mut inline_time = Duration::ZERO;
		let mut prepared_time = Duration::ZERO;
		write_timing::observe(
			Box::new(move |sample| {
				if matches!(sample, Some((Phase::PrepareHit, _, 1, false))) {
					observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
				}
			}),
			async {
				for (i, group) in batches.chunks(4).enumerate() {
					let mut candidates = Vec::new();
					for batch in group {
						let candidate =
							prepare_spansh_chunk(&mut reader, Arc::clone(batch), "fixture".into())
								.await?;
						assert_eq!(candidate.reconciled.encoded.is_none(), phase == "replay");
						candidates.push(candidate);
					}
					let mut inline_tx = inline.begin().await?;
					let mut prepared_tx = writer.begin().await?;
					for (index, (batch, candidate)) in group.iter().zip(&candidates).enumerate() {
						// Alternate call order to reduce scheduling and cache bias.
						let (old, new) = if (i + index).is_multiple_of(2) {
							let start = Instant::now();
							let old = ingest_spansh_chunk(&mut inline_tx, batch, "fixture").await?;
							inline_time += start.elapsed();
							let start = Instant::now();
							let new =
								ingest_prepared_spansh_chunk(&mut prepared_tx, candidate).await?;
							prepared_time += start.elapsed();
							(old, new)
						} else {
							let start = Instant::now();
							let new =
								ingest_prepared_spansh_chunk(&mut prepared_tx, candidate).await?;
							prepared_time += start.elapsed();
							let start = Instant::now();
							let old = ingest_spansh_chunk(&mut inline_tx, batch, "fixture").await?;
							inline_time += start.elapsed();
							(old, new)
						};
						assert_eq!(serde_json::to_value(old)?, serde_json::to_value(new)?);
					}
					inline_tx.commit().await?;
					prepared_tx.commit().await?;
				}
				Ok::<_, anyhow::Error>(())
			},
		)
		.await?;
		assert_eq!(
			hits.load(std::sync::atomic::Ordering::Relaxed),
			batches.len(),
			"{phase}"
		);
		assert_eq!(
			snapshot(&mut inline).await?,
			snapshot(&mut writer).await?,
			"{phase}"
		);
		let batch_count = f64::from(u32::try_from(batches.len())?);
		eprintln!(
			"{phase}: {:.3} → {:.3} ms/chunk ({} chunks)",
			inline_time.as_secs_f64() * 1000. / batch_count,
			prepared_time.as_secs_f64() * 1000. / batch_count,
			batches.len()
		);
	}

	// Both candidates see the old snapshot. The first write moves address 1
	// and compaction moves its former neighbors. The second needs both changes.
	let first = vec![fixture_system(1, 3)];
	let mut overlapping = fixture_system(1, 2);
	overlapping["lateArrival"] = json!("retained from the overlapping chunk");
	let second = vec![overlapping, fixture_system(2, 4)];
	let candidate = prepare_spansh_chunk(&mut reader, first.clone().into(), "first".into()).await?;
	let stale = prepare_spansh_chunk(&mut reader, second.clone().into(), "second".into()).await?;
	let mut prepared_tx = writer.begin().await?;
	ingest_prepared_spansh_chunk(&mut prepared_tx, &candidate).await?;
	ingest_prepared_spansh_chunk(&mut prepared_tx, &stale).await?;
	prepared_tx.commit().await?;
	let mut inline_tx = inline.begin().await?;
	ingest_spansh_chunk(&mut inline_tx, &first, "first").await?;
	ingest_spansh_chunk(&mut inline_tx, &second, "second").await?;
	inline_tx.commit().await?;
	assert_eq!(snapshot(&mut inline).await?, snapshot(&mut writer).await?);

	inline.close().await?;
	writer.close().await?;
	reader.close().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL full prepared rebuild proof"]
async fn prepared_group_rechecks_new_duplicate_address() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut reader = database.connect().await?;
	let mut writer = database.connect().await?;
	migrate(&mut writer).await?;

	let address = 1234;
	let mut first = fixture_system(address, 1);
	first["onlyInFirstChunk"] = json!("retained after the second write");
	let second = fixture_system(address, 2);
	let first = prepare_spansh_chunk(&mut reader, vec![first].into(), "first".into()).await?;
	let second = prepare_spansh_chunk(&mut reader, vec![second].into(), "second".into()).await?;
	assert!(first.membership.is_empty() && second.membership.is_empty());

	let paths = Arc::new(Mutex::new(Vec::new()));
	let observed = Arc::clone(&paths);
	write_timing::observe(
		Box::new(move |sample| {
			if let Some((phase @ (Phase::PrepareHit | Phase::RecordRebuildFull), _, rows, error)) =
				sample
			{
				assert_eq!((rows, error), (1, false));
				observed.lock().unwrap().push(phase.name());
			}
		}),
		async {
			let mut tx = writer.begin().await?;
			ingest_prepared_spansh_chunk(&mut tx, &first).await?;
			ingest_prepared_spansh_chunk(&mut tx, &second).await?;
			tx.commit().await?;
			Ok::<_, anyhow::Error>(())
		},
	)
	.await?;
	assert_eq!(
		*paths.lock().unwrap(),
		["prepare_hit", "record_rebuild_full"]
	);
	let retained = record(&mut reader, &address.to_string()).await?.unwrap();
	assert_eq!(
		retained.system["onlyInFirstChunk"],
		"retained after the second write"
	);
	assert_eq!(retained.system["date"], "2025-01-02T00:00:00Z");
	let refs: Vec<(i32, i32)> =
		sqlx::query_as("SELECT refs,entries FROM edda_galaxy.system_record_chunk")
			.fetch_all(&mut reader)
			.await?;
	assert_eq!(refs, [(1, 1)]);

	let replay = prepare_spansh_chunk(
		&mut reader,
		vec![fixture_system(address, 2)].into(),
		"second".into(),
	)
	.await?;
	assert_eq!(replay.membership.len(), 1);
	assert!(replay.reconciled.encoded.is_none());
	sqlx::raw_sql(
		"DELETE FROM edda_galaxy.system_record_location; DELETE FROM edda_galaxy.system_record_chunk",
	)
	.execute(&mut writer)
	.await?;
	ingest_prepared_spansh_chunk(&mut writer, &replay).await?;
	assert!(record(&mut reader, &address.to_string()).await?.is_some());
	drop((reader, writer));
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL shared preparation recheck proof"]
async fn shared_group_read_rechecks_rewritten_chunk() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut reader = database.connect().await?;
	let mut writer = database.connect().await?;
	migrate(&mut writer).await?;
	fix_receipt_time(&mut writer).await?;
	let mut inline = test_database(&pg).await?;

	let (updated, repacked, kept) = (1234, 1235, 1236);
	let mut seed = fixture_system(updated, 1);
	seed["onlyInSeed"] = json!("retained after both writes");
	let seed = [seed, fixture_system(repacked, 1)];
	let mut stable = fixture_system(kept, 1);
	stable["bodies"][0] = json!({
		"bodyId":1,"name":"A 1","updateTime":"2025-01-01T00:00:00Z",
		"type":"Planet","subType":"Water world","terraformingState":"Terraformable",
		"earthMasses":1.0,"signals":{"updateTime":"2025-01-01T00:00:00Z",
			"signals":{"Biological":2}}
	});
	for db in [&mut writer, &mut inline] {
		ingest_spansh_chunk(db, &seed, "seed").await?;
		ingest_spansh_chunk(db, std::slice::from_ref(&stable), "seed").await?;
	}
	let mut first = fixture_system(updated, 2);
	first["onlyInFirst"] = json!("must be read again");
	let first: Arc<[Value]> = vec![first].into();
	let second: Arc<[Value]> = [updated, repacked, kept]
		.map(|address| {
			let mut system = fixture_system(address, 3);
			system["stations"].as_array_mut().unwrap().truncate(1);
			system
		})
		.to_vec()
		.into();
	let digests = second.iter().map(hash).collect::<Vec<_>>().into();
	let source = Arc::new(SpanshSourceBatch::new(&second, digests)?);

	let samples = Arc::new(Mutex::new(Vec::new()));
	let observed = Arc::clone(&samples);
	let second_report = write_timing::observe(
		Box::new(move |sample| {
			if let Some((
				phase @ (Phase::PreparePayload
				| Phase::PrepareHit
				| Phase::RecordRebuildPartial
				| Phase::RecordRebuildFull),
				_,
				rows,
				false,
			)) = sample
			{
				observed.lock().unwrap().push((phase.name(), rows));
			}
		}),
		async {
			let prepared = prepare_spansh_source_group(
				&mut reader,
				vec![
					SpanshPreparationBatch {
						systems: Arc::clone(&first),
						source: None,
					},
					SpanshPreparationBatch {
						systems: Arc::clone(&second),
						source: Some(Arc::clone(&source)),
					},
				],
				"group",
			)
			.await?;
			let mut tx = writer.begin().await?;
			// Updating one member also repacks the remaining member. The
			// system stored separately still has its prepared location.
			ingest_prepared_spansh_chunk(&mut tx, &prepared[0]).await?;
			let second_report = ingest_prepared_spansh_chunk(&mut tx, &prepared[1]).await?;
			tx.commit().await?;
			Ok::<_, anyhow::Error>(second_report)
		},
	)
	.await?;
	assert_eq!(
		*samples.lock().unwrap(),
		[
			("prepare_payload", 2),
			("prepare_hit", 1),
			("record_rebuild_partial", 2)
		]
	);
	let mut tx = inline.begin().await?;
	ingest_spansh_chunk(&mut tx, &first, "group").await?;
	assert_eq!(
		serde_json::to_value(second_report)?,
		serde_json::to_value(
			ingest_spansh_source_chunk(&mut tx, &second, "group", &source).await?
		)?
	);
	tx.commit().await?;
	assert_eq!(snapshot(&mut inline).await?, snapshot(&mut writer).await?);
	assert!(source.is_replay(&mut writer).await?);
	assert_body_projections_match(&mut writer, &mut inline).await?;
	drop((reader, writer, inline));
	pg.stop().await
}

async fn assert_body_projections_match(
	writer: &mut PgConnection,
	inline: &mut PgConnection,
) -> Result<()> {
	for table in ["body_signal", "body_value"] {
		let query = format!(
			"SELECT row_to_json(t)::text FROM edda_galaxy.{table} t ORDER BY system_address,body_id"
		);
		let refreshed: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(query.as_str()))
			.fetch_all(&mut *writer)
			.await?;
		let rebuilt: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
			.fetch_all(&mut *inline)
			.await?;
		assert!(!refreshed.is_empty(), "{table}");
		assert_eq!(refreshed, rebuilt, "{table}");
	}
	Ok(())
}

// SplitMix64 keeps the randomized fixture reproducible without a new dependency.
struct Rng(u64);

impl Rng {
	fn next(&mut self) -> u64 {
		self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
		let mut z = self.0;
		z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
		z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
		z ^ (z >> 31)
	}

	fn below(&mut self, n: u64) -> u64 {
		self.next() % n
	}

	fn sample(&mut self, pool: u64, count: u64) -> Vec<u64> {
		let mut addresses: Vec<_> = (1..=pool).collect();
		for i in 0..count {
			let j = i + self.below(pool - i);
			addresses.swap(usize::try_from(i).unwrap(), usize::try_from(j).unwrap());
		}
		addresses.truncate(usize::try_from(count).unwrap());
		addresses
	}
}

// Observation days are drawn from the whole month, so later writes can carry
// older fields that reconciliation must drop.
fn random_system(rng: &mut Rng, address: u64) -> Value {
	let day = 1 + u32::try_from(rng.below(27)).unwrap();
	let time = format!("2025-01-{day:02}T00:00:00Z");
	let mut system = fixture_system(address, day);
	system[format!("field{}", rng.below(4))] = json!(rng.below(3));
	let kinds = [
		"Water world",
		"Earth-like world",
		"High metal content world",
	];
	let bodies = (1..=1 + rng.below(2))
		.map(|body| {
			let mut value = json!({
				"bodyId":body,"name":format!("A {body}"),"updateTime":time,"type":"Planet",
				"subType":kinds[usize::try_from(rng.below(3)).unwrap()],"earthMasses":1.0,
				"signals":{"updateTime":time,"signals":{"Biological":rng.below(4)}},
			});
			if rng.below(2) == 0 {
				value["terraformingState"] = json!("Terraformable");
			}
			value
		})
		.collect::<Vec<_>>();
	system["bodies"] = bodies.into();
	if rng.below(3) == 0 {
		system["stations"].as_array_mut().unwrap().truncate(1);
	}
	system
}

async fn galaxy_state(db: &mut PgConnection) -> Result<Vec<(String, Vec<String>)>> {
	let tables: Vec<String> = sqlx::query_scalar(
		"SELECT table_name::text FROM information_schema.tables
		 WHERE table_schema='edda_galaxy' AND table_type='BASE TABLE' AND table_name<>'write_timing'
		 ORDER BY table_name",
	)
	.fetch_all(&mut *db)
	.await?;
	let mut state = Vec::new();
	for table in tables {
		let rows = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
			"SELECT row_to_json(t)::text FROM edda_galaxy.{table} t ORDER BY 1"
		)))
		.fetch_all(&mut *db)
		.await?;
		state.push((table, rows));
	}
	Ok(state)
}

// Twelve of the 48 addresses start unseeded, so a group can add them
// between preparation and writing.
const RANDOM_POOL: u64 = 48;
const RANDOM_SEEDED: u64 = 36;

fn random_group(rng: &mut Rng, history: &mut Vec<Arc<[Value]>>) -> Vec<SpanshPreparationBatch> {
	(0..2 + rng.below(5))
		.map(|_| {
			// Exact replays exercise the digest proof after neighbors move.
			let systems = if !history.is_empty() && rng.below(4) == 0 {
				let index = rng.below(history.len() as u64);
				Arc::clone(&history[usize::try_from(index).unwrap()])
			} else {
				let count = 1 + rng.below(8);
				let systems: Arc<[Value]> = rng
					.sample(RANDOM_POOL, count)
					.into_iter()
					.map(|address| random_system(rng, address))
					.collect::<Vec<_>>()
					.into();
				history.push(Arc::clone(&systems));
				systems
			};
			let source = (rng.below(2) == 0).then(|| {
				let digests = systems.iter().map(hash).collect::<Vec<_>>().into();
				Arc::new(SpanshSourceBatch::new(&systems, digests).unwrap())
			});
			SpanshPreparationBatch { systems, source }
		})
		.collect()
}

// Prepare every batch against the same snapshot, then write them in order in
// one transaction. Earlier writes can move later batches' addresses, and
// compaction can renumber their neighbors.
async fn write_prepared_group(
	reader: &mut PgConnection,
	writer: &mut PgConnection,
	batches: Vec<SpanshPreparationBatch>,
	artifact: &str,
	paths: &mut BTreeMap<&'static str, u64>,
) -> Result<Vec<IngestReport>> {
	let samples = Arc::new(Mutex::new(Vec::new()));
	let observed = Arc::clone(&samples);
	let reports = write_timing::observe(
		Box::new(move |sample| {
			if let Some((
				phase @ (Phase::PrepareHit
				| Phase::RecordRebuildPartial
				| Phase::RecordRebuildFull
				| Phase::RecordMaintenance),
				_,
				rows,
				false,
			)) = sample
				&& (!matches!(phase, Phase::RecordMaintenance) || rows > 0)
			{
				observed.lock().unwrap().push((phase.name(), rows));
			}
		}),
		async {
			let prepared = prepare_spansh_source_group(reader, batches, artifact).await?;
			let mut tx = writer.begin().await?;
			let mut reports = Vec::new();
			for chunk in &prepared {
				reports.push(ingest_prepared_spansh_chunk(&mut tx, chunk).await?);
			}
			tx.commit().await?;
			Ok::<_, anyhow::Error>(reports)
		},
	)
	.await?;
	for (phase, rows) in samples.lock().unwrap().iter() {
		*paths.entry(phase).or_default() += 1;
		if phase.starts_with("record_rebuild") {
			*paths.entry("refreshed_addresses").or_default() += rows;
		}
	}
	Ok(reports)
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL randomized partial and full rebuild differential"]
async fn partial_refresh_matches_full_rebuild_for_random_moves() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut paths = BTreeMap::<&'static str, u64>::new();
	for seed in [0x5eed_0001_u64, 0x5eed_0002, 0x5eed_0003] {
		let database = pg.create_database().await?;
		let mut reader = database.connect().await?;
		let mut writer = database.connect().await?;
		migrate(&mut writer).await?;
		fix_receipt_time(&mut writer).await?;
		let mut inline = test_database(&pg).await?;
		let mut rng = Rng(seed);
		let mut seeded = 0;
		while seeded < RANDOM_SEEDED {
			let size = (1 + rng.below(8)).min(RANDOM_SEEDED - seeded);
			let systems: Vec<_> = (seeded + 1..=seeded + size)
				.map(|address| random_system(&mut rng, address))
				.collect();
			for db in [&mut writer, &mut inline] {
				ingest_spansh_chunk(db, &systems, "seed").await?;
			}
			seeded += size;
		}
		let mut history = Vec::new();
		for round in 0..30 {
			let artifact = format!("round{}", round % 3);
			let batches = random_group(&mut rng, &mut history);
			let expected: Vec<_> = batches
				.iter()
				.map(|batch| (Arc::clone(&batch.systems), batch.source.clone()))
				.collect();
			let reports =
				write_prepared_group(&mut reader, &mut writer, batches, &artifact, &mut paths)
					.await?;
			// The inline path reads and reconciles every admitted address.
			let mut tx = inline.begin().await?;
			for ((systems, source), report) in expected.iter().zip(reports) {
				let rebuilt = match source {
					Some(source) => {
						ingest_spansh_source_chunk(&mut tx, systems, &artifact, source).await?
					}
					None => ingest_spansh_chunk(&mut tx, systems, &artifact).await?,
				};
				assert_eq!(
					serde_json::to_value(report)?,
					serde_json::to_value(rebuilt)?,
					"seed {seed:#x} round {round}"
				);
			}
			tx.commit().await?;
			assert_eq!(
				galaxy_state(&mut writer).await?,
				galaxy_state(&mut inline).await?,
				"seed {seed:#x} round {round}"
			);
			for source in expected.iter().filter_map(|(_, source)| source.as_ref()) {
				assert_eq!(
					source.is_replay(&mut writer).await?,
					source.is_replay(&mut inline).await?,
					"seed {seed:#x} round {round}"
				);
			}
		}
		assert_body_projections_match(&mut writer, &mut inline).await?;
		drop((reader, writer, inline));
	}
	eprintln!("{paths:?}");
	// The fixture must exercise every writer path and repack fragmented
	// chunks, which renumbers members that no batch updated.
	for phase in [
		"prepare_hit",
		"record_rebuild_partial",
		"record_rebuild_full",
		"record_maintenance",
	] {
		assert!(paths.get(phase).is_some_and(|&count| count > 0), "{phase}");
	}
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL projection-version replay proof"]
async fn previous_projection_replays_the_same_station_observation() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	let systems: Arc<[Value]> = vec![json!({
		"id64": 7,
		"name": "System",
		"date": "2026-01-01T00:00:00Z",
		"stations": [{
			"id": 17,
			"name": "Station",
			"type": "Settlement",
			"landingPads": {"small": 1, "medium": 0, "large": 0},
			"services": ["refuel"],
			"distanceToArrival": 12,
		}],
	})]
	.into();
	let digests: Arc<[String]> = vec![hash(&systems[0])].into();
	let previous = Arc::new(SpanshSourceBatch::with_projection_version(
		&systems,
		Arc::clone(&digests),
		SPANSH_PROJECTION_VERSION - 1,
	)?);
	let current = SpanshSourceBatch::new(&systems, digests)?;
	let mut input = chunk_input(&systems)?;
	// Seed the previous station projection while retaining the same raw record.
	for patch in input
		.patches
		.iter_mut()
		.filter(|patch| patch.kind == "station")
	{
		let fields = patch.data.as_object_mut().unwrap();
		for field in ["landingPads", "services", "distanceToArrival"] {
			fields.remove(field);
		}
	}
	let mut old = prepare_reconciled(
		Arc::clone(&systems),
		"source".to_owned(),
		input,
		Membership::new(),
		BTreeMap::new(),
		Some(Arc::clone(&previous)),
	)?;
	old.reconciled
		.encoded
		.as_mut()
		.unwrap()
		.station_patches
		.clear();
	ingest_prepared_spansh_chunk(&mut db, &old).await?;
	assert!(previous.is_replay(&mut db).await?);

	let station =
		"SELECT data FROM edda_galaxy.entity WHERE world='live' AND kind='station' AND key='17'";
	let before: Value = sqlx::query_scalar(station).fetch_one(&mut db).await?;
	assert!(before["landingPads"].is_null());
	assert!(!current.is_replay(&mut db).await?);
	ingest_spansh_source_chunk(&mut db, &systems, "source", &current).await?;
	let after: Value = sqlx::query_scalar(station).fetch_one(&mut db).await?;
	assert_eq!(
		after["landingPads"],
		json!({"small": 1, "medium": 0, "large": 0})
	);
	assert_eq!(after["services"], json!(["Refuel"]));
	assert_eq!(after["distanceToArrival"], 12);
	assert!(current.is_replay(&mut db).await?);

	db.close().await?;
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL replay-proof invalidation"]
async fn replay_proof_requires_evidence_membership_and_cutoff() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	let systems = [
		json!({"id64":7, "name":"System", "coords":{"x":0,"y":0,"z":0}, "date":"2026-01-01T00:00:00Z"}),
	];
	let digests: Arc<[String]> = vec![hash(&systems[0])].into();
	let source = SpanshSourceBatch::new(&systems, digests)?;
	ingest_spansh_source_chunk(&mut db, &systems, "source", &source).await?;
	assert!(source.is_replay(&mut db).await?);

	sqlx::query("DELETE FROM edda_galaxy.evidence WHERE hash=(SELECT source_batch[2] FROM edda_galaxy.system_record_location WHERE address='7')")
		.execute(&mut db)
		.await?;
	assert!(!source.is_replay(&mut db).await?);
	// A legacy writer clears the proof in its membership upsert.
	let systems = [
		json!({"id64":8, "name":"System", "coords":{"x":0,"y":0,"z":0}, "date":"2026-01-01T00:00:00Z"}),
	];
	let source = SpanshSourceBatch::new(&systems, vec![hash(&systems[0])].into())?;
	ingest_spansh_source_chunk(&mut db, &systems, "source", &source).await?;
	assert!(source.is_replay(&mut db).await?);
	let newer = [
		json!({"id64":8, "name":"Newer", "coords":{"x":0,"y":0,"z":0}, "date":"2026-01-02T00:00:00Z"}),
	];
	ingest_spansh_chunk(&mut db, &newer, "legacy").await?;
	assert!(!source.is_replay(&mut db).await?);

	let mut with_future_body = systems;
	with_future_body[0]["bodies"] = json!([
		{"bodyId": 2, "name": "Future body", "updateTime": "2026-02-01T00:00:00Z"}
	]);
	let source =
		SpanshSourceBatch::new(&with_future_body, vec![hash(&with_future_body[0])].into())?;
	let early = "2026-01-31T00:00:00.000000000Z";
	let late = "2026-02-02T00:00:00.000000000Z";
	let input = chunk_input_at(&with_future_body, early.into())?;
	write_chunk(
		&mut db,
		&with_future_body,
		"source",
		&input,
		None,
		Some(&source),
	)
	.await?;
	assert!(read_body(&mut db, 8, 2).await?.is_none());
	assert!(!source.is_replay_at(&mut db, late).await?);
	let input = chunk_input_at(&with_future_body, late.into())?;
	write_chunk(
		&mut db,
		&with_future_body,
		"source",
		&input,
		None,
		Some(&source),
	)
	.await?;
	assert_eq!(
		read_body(&mut db, 8, 2).await?.unwrap()["name"],
		"Future body"
	);
	db.close().await?;
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL one-million-system membership footprint emulation"]
async fn measure_replay_membership_footprint() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	sqlx::query("SET statement_timeout = '60s'")
		.execute(&mut db)
		.await?;
	// Run ten independent 100k-row partitions per layout so the emulation
	// stays inside the owned cluster's storage limit even for the old layout.
	for layout in ["main", "separate", "inline"] {
		sqlx::raw_sql(
			"CREATE UNLOGGED TABLE public.membership (
			 address text PRIMARY KEY, chunk text NOT NULL, ordinal integer NOT NULL
			);
			CREATE INDEX ON public.membership(chunk);",
		)
		.execute(&mut db)
		.await?;
		if layout != "main" {
			sqlx::query(
				"ALTER TABLE public.membership ADD COLUMN source_digest bytea, ADD COLUMN source_batch text[]",
			)
			.execute(&mut db)
			.await?;
		}
		let mut bytes = 0_i64;
		for partition in 0_i64..10 {
			sqlx::query("TRUNCATE public.membership")
				.execute(&mut db)
				.await?;
			let insert = if layout == "inline" {
				"INSERT INTO public.membership
				 SELECT (1000000000000000000+n)::text, repeat(md5((n/64)::text),2), (n%64)::int,
				        decode(repeat(md5(n::text),2),'hex'),
				        CASE WHEN n%64=0
				             THEN ARRAY[repeat(md5(n::text),2),repeat(md5(n::text),2),'2026-01-01T00:00:00.000000000Z'] END
				 FROM generate_series($1::bigint,$1+99999) n"
			} else {
				"INSERT INTO public.membership(address,chunk,ordinal)
				 SELECT (1000000000000000000+n)::text, repeat(md5((n/64)::text),2), (n%64)::int
				 FROM generate_series($1::bigint,$1+99999) n"
			};
			sqlx::query(insert)
				.bind(partition * 100_000)
				.execute(&mut db)
				.await?;
			if layout == "separate" {
				sqlx::query(
					"UPDATE public.membership SET source_digest=decode(repeat(md5(address),2),'hex'),
						source_batch=CASE WHEN ordinal=0 THEN
							ARRAY[repeat(md5(address),2),repeat(md5(address),2),'2026-01-01T00:00:00.000000000Z'] END",
				)
				.execute(&mut db)
				.await?;
			}
			bytes +=
				sqlx::query_scalar::<_, i64>("SELECT pg_total_relation_size('public.membership')")
					.fetch_one(&mut db)
					.await?;
			pg.assert_storage_bound()?;
		}
		eprintln!(
			"membership {layout}: {bytes} bytes across 1,000,000 systems, {:.1} B/system",
			f64::from(u32::try_from(bytes)?) / 1_000_000.
		);
		sqlx::query("DROP TABLE public.membership")
			.execute(&mut db)
			.await?;
	}
	db.close().await?;
	pg.stop().await
}
