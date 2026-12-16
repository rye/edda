use anyhow::Result;
use edda_galaxy::backfill::{
	DryCursor, Extractor, READ_NEXT_CHUNKS, System, backfill_wins, batch, prepare, progress,
};
use edda_galaxy::{ingest_spansh_chunk, migrate_online};
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use std::time::{Duration, Instant};

struct Names<const REVISION: i32, const OTHER: bool = false>;
impl<const REVISION: i32, const OTHER: bool> Extractor for Names<REVISION, OTHER> {
	const NAME: &'static str = if OTHER { "other" } else { "names" };
	const REVISION: i32 = REVISION;

	async fn write(&self, db: &mut PgConnection, systems: &[System<'_>]) -> Result<()> {
		for system in systems {
			let value = &system.record["name"];
			let time = system.stamps["/name"][0].as_str().unwrap();
			sqlx::query(
				"INSERT INTO public.fixture VALUES ($1,$2,$3,false,0) ON CONFLICT DO NOTHING",
			)
			.bind(system.address)
			.bind(value)
			.bind(time)
			.execute(&mut *db)
			.await?;
			let (stored, stored_time, forward): (Value, String, bool) = sqlx::query_as(
				"SELECT value,observed,forward FROM public.fixture WHERE address=$1 FOR UPDATE",
			)
			.bind(system.address)
			.fetch_one(&mut *db)
			.await?;
			let (value, time, forward) =
				if backfill_wins(time, value, &stored_time, &stored, forward) {
					(value, time, false)
				} else {
					(&stored, stored_time.as_str(), forward)
				};
			sqlx::query(
				"UPDATE public.fixture SET value=$2,observed=$3,forward=$4,visits=visits+1 WHERE address=$1",
			)
			.bind(system.address)
			.bind(value)
			.bind(time)
			.bind(forward)
			.execute(&mut *db)
			.await?;
		}
		Ok(())
	}
}

async fn fixture(pg: &IsolatedPostgres) -> Result<IsolatedDatabase> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	sqlx::query("CREATE TABLE public.fixture(address text PRIMARY KEY,value jsonb NOT NULL,observed text NOT NULL,forward bool NOT NULL,visits integer NOT NULL)").execute(&mut db).await?;
	Ok(database)
}

fn system(address: u64) -> Value {
	json!({
		"id64":address,"name":format!("Synthetic {address}"),
		"date":"2026-01-01T00:00:00Z","coords":{"x":1,"y":2,"z":3},
	})
}

async fn ingest(db: &mut PgConnection, systems: &[Value]) -> Result<()> {
	ingest_spansh_chunk(db, systems, "synthetic-backfill").await?;
	Ok(())
}

#[derive(Default)]
struct Walk {
	chunks: u64,
	systems: u64,
	bytes: usize,
	decoded: usize,
	read: Duration,
	decode: Duration,
	write: Duration,
}

async fn walk<E: Extractor>(db: &mut PgConnection, extractor: &E) -> Result<Walk> {
	prepare::<E>(db, None, false).await?;
	let mut walk = Walk::default();
	for shard in 0..16 {
		while let Some(result) = batch(db, extractor, shard, 16, None).await? {
			walk.chunks += u64::from(result.chunks);
			walk.systems += u64::from(result.systems);
			walk.bytes += result.compressed_bytes;
			walk.decoded += result.decoded_bytes;
			walk.read += result.read;
			walk.decode += result.decode;
			walk.write += result.write;
		}
	}
	Ok(walk)
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL backfill proof"]
async fn chunk_reads_use_the_record_indexes() -> Result<()> {
	// The work list orders hashes with COLLATE "C" while the record
	// indexes use the default collation. An implicit "C" comparison makes
	// both lateral lookups scan their whole table once per key.
	let mut pg = IsolatedPostgres::start().await?;
	let database = fixture(&pg).await?;
	let mut db = database.connect().await?;
	for address in 1..=4 {
		ingest(&mut db, &[system(address)]).await?;
	}
	prepare::<Names<1>>(&mut db, None, true).await?;
	sqlx::query("SET enable_seqscan = off")
		.execute(&mut db)
		.await?;
	let plan: Vec<String> =
		sqlx::query_scalar(sqlx::AssertSqlSafe(format!("EXPLAIN {READ_NEXT_CHUNKS}")))
			.bind(0_i64)
			.bind("")
			.bind(0_i64)
			.bind(1_i64 << 32)
			.bind(16_i64)
			.bind(i64::MAX)
			.fetch_all(&mut db)
			.await?;
	let plan = plan.join("\n");
	assert!(plan.contains("system_record_chunk_pkey"), "{plan}");
	assert!(
		plan.contains("galaxy_system_record_location_chunk"),
		"{plan}"
	);
	// The hash must be the index condition, not a filter over a full index scan.
	assert!(plan.contains("Index Cond: (hash ="), "{plan}");
	assert!(plan.contains("Index Cond: (chunk ="), "{plan}");
	assert!(!plan.contains("Seq Scan on system_record_"), "{plan}");
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL backfill proof"]
async fn resume_revision_and_precedence() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = fixture(&pg).await?;
	let mut db = database.connect().await?;
	for address in [1, 2, u64::MAX] {
		ingest(&mut db, &[system(address)]).await?;
	}
	sqlx::query("INSERT INTO public.fixture VALUES ('1','\"Newer forward\"','2026-12-01T00:00:00.000000000Z',true,0),
		('2','\"Equal forward\"','2026-01-01T00:00:00.000000000Z',true,0)")
		.execute(&mut db).await?;
	let hash: String = sqlx::query_scalar("SELECT min(hash) FROM edda_galaxy.system_record_chunk")
		.fetch_one(&mut db)
		.await?;
	let mut dry = DryCursor::default();
	prepare::<Names<1>>(&mut db, None, true).await?;
	assert!(
		batch(&mut db, &Names::<1>, 0, 1, Some(&mut dry))
			.await?
			.is_some()
	);
	assert_eq!(progress(&mut db).await?, json!([]));
	prepare::<Names<1>>(&mut db, None, false).await?;
	// A failed cursor update must also roll back derived writes.
	sqlx::query(
		"ALTER TABLE edda_galaxy.backfill_toast_cursor ADD CONSTRAINT fixture_block_commit CHECK(chunks=0)",
	)
	.execute(&mut db)
	.await?;
	assert!(batch(&mut db, &Names::<1>, 0, 1, None).await.is_err());
	assert_eq!(progress(&mut db).await?, json!([]));
	let visits: i64 = sqlx::query_scalar("SELECT coalesce(sum(visits),0) FROM public.fixture")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(visits, 0);
	sqlx::query(
		"ALTER TABLE edda_galaxy.backfill_toast_cursor DROP CONSTRAINT fixture_block_commit",
	)
	.execute(&mut db)
	.await?;
	assert!(batch(&mut db, &Names::<1>, 0, 1, None).await?.is_some());
	assert_eq!(progress(&mut db).await?[0]["last_hash"], hash);
	db.close().await?;
	let mut db = database.connect().await?;
	assert_eq!(walk(&mut db, &Names::<1>).await?.systems, 2);
	let rows: Vec<(Value, i32)> =
		sqlx::query_as("SELECT value,visits FROM public.fixture ORDER BY address COLLATE \"C\"")
			.fetch_all(&mut db)
			.await?;
	assert_eq!(
		rows,
		[
			(json!("Newer forward"), 1),
			(json!(format!("Synthetic {}", u64::MAX)), 1),
			(json!("Equal forward"), 1)
		]
	);
	assert_eq!(walk(&mut db, &Names::<1, true>).await?.systems, 3);
	assert_eq!(walk(&mut db, &Names::<2>).await?.systems, 3);
	assert_eq!(walk(&mut db, &Names::<1, true>).await?.systems, 0);
	assert!(batch(&mut db, &Names::<1>, 0, 1, None).await.is_err());
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL backfill proof"]
async fn concurrent_import_fragmentation_and_deleted_chunk() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = fixture(&pg).await?;
	let mut db = database.connect().await?;
	for address in [1, 3, 5] {
		ingest(&mut db, &[system(address), system(address + 1)]).await?;
	}
	let original: Vec<String> =
		sqlx::query_scalar("SELECT hash FROM edda_galaxy.system_record_chunk ORDER BY hash")
			.fetch_all(&mut db)
			.await?;
	let mut writer = database.connect().await?;
	let mut transaction = writer.begin().await?;
	let updates = [1, 3, 5].map(|address| {
		let mut value = system(address);
		value["date"] = json!("2026-02-01T00:00:00Z");
		value
	});
	ingest(&mut transaction, &updates).await?;
	// The nested importer transaction still holds the record write lock.
	// This run must read the old committed snapshot without waiting on it.
	assert_eq!(
		tokio::time::timeout(Duration::from_secs(3), walk(&mut db, &Names::<1>))
			.await??
			.systems,
		6
	);
	transaction.commit().await?;
	let remaining: Vec<String> =
		sqlx::query_scalar("SELECT hash FROM edda_galaxy.system_record_chunk WHERE refs<entries")
			.fetch_all(&mut db)
			.await?;
	assert_eq!(remaining.len(), 1);
	assert!(original.contains(&remaining[0]));
	let deleted: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM unnest($1::text[]) planned(hash)
		 WHERE NOT EXISTS (SELECT FROM edda_galaxy.system_record_chunk c WHERE c.hash=planned.hash)",
	)
	.bind(&original)
	.fetch_one(&mut db)
	.await?;
	assert_eq!(deleted, 2);
	assert_eq!(walk(&mut db, &Names::<2>).await?.systems, 6);
	let visits: Vec<i32> = sqlx::query_scalar("SELECT visits FROM public.fixture ORDER BY address")
		.fetch_all(&mut db)
		.await?;
	assert_eq!(visits, [2; 6]);
	pg.stop().await
}

#[tokio::test]
#[ignore = "synthetic release backfill throughput"]
async fn release_throughput() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = fixture(&pg).await?;
	let mut db = database.connect().await?;
	for offset in 0..128 {
		let records: Vec<_> = (1..=64).map(|index| {
			let address = offset * 64 + index;
			let mut record = system(address);
			let payload: Vec<_> = (0..23)
				.map(|part| format!("{:x}", Sha256::digest(format!("{address}/{part}").as_bytes())))
				.collect();
			record["bodies"] = json!([{"bodyId":1,"name":"Synthetic A 1","updateTime":"2026-01-01T00:00:00Z","sample":payload}]);
			record
		}).collect();
		ingest(&mut db, &records).await?;
	}
	let start = Instant::now();
	let walk = walk(&mut db, &Names::<1>).await?;
	let elapsed = start.elapsed();
	assert_eq!((walk.chunks, walk.systems), (128, 8192));
	println!(
		"chunks={} systems={} compressed_bytes={} decoded_bytes={} elapsed={elapsed:?} read={:?} decode={:?} writes={:?}",
		walk.chunks, walk.systems, walk.bytes, walk.decoded, walk.read, walk.decode, walk.write
	);
	pg.stop().await
}

fn station_system(address: u64) -> Value {
	let mut record = system(address);
	record["stations"] = json!([{
		"id":address,"name":"Synthetic Port","type":"Coriolis Starport",
		"updateTime":"2026-01-01T00:00:00Z","landingPads":{"small":2,"medium":1,"large":4},
		"services":["Universal Cartographics"],"distanceToArrival":32,
	}]);
	record
}

async fn forget_station_fields(db: &mut PgConnection) -> Result<()> {
	sqlx::query(
		"UPDATE edda_galaxy.entity
		 SET data=data-ARRAY['landingPads','services','distanceToArrival'],
		     provenance=jsonb_set(provenance,'{x}',(provenance->'x')-ARRAY['landingPads','services','distanceToArrival'])
		 WHERE kind='station'",
	)
	.execute(db)
	.await?;
	Ok(())
}

async fn station_entity(db: &mut PgConnection, key: &str) -> Result<(Value, Value)> {
	let (data, provenance): (Value, Value) = sqlx::query_as(
		"SELECT data,provenance FROM edda_galaxy.entity WHERE world='live' AND kind='station' AND key=$1",
	)
	.bind(key)
	.fetch_one(db)
	.await?;
	let stamps = edda_galaxy::expand_provenance(&provenance, &data)?;
	Ok((data, stamps))
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL station backfill proof"]
async fn stations_backfill_is_idempotent_and_preserves_forward_fields() -> Result<()> {
	use edda_galaxy::backfill::Stations;
	let mut pg = IsolatedPostgres::start().await?;
	let database = fixture(&pg).await?;
	let mut db = database.connect().await?;
	ingest(&mut db, &[station_system(42)]).await?;
	forget_station_fields(&mut db).await?;
	let docked = json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
		"header":{"gameversion":"4.0"},
		"message":{"event":"Docked","timestamp":"2026-02-01T00:00:00Z","StarSystem":"Synthetic 42",
			"SystemAddress":42,"StarPos":[1,2,3],"MarketID":42,"StationName":"Synthetic Port",
			"LandingPads":{"Small":2,"Medium":1,"Large":0}},
	});
	edda_galaxy::ingest_eddn(&mut db, &docked, "eddn-fixture").await?;
	assert_eq!(walk(&mut db, &Stations).await?.systems, 1);
	let first = station_entity(&mut db, "42").await?;
	assert_eq!(first.0["landingPads"]["large"], 0);
	assert_eq!(first.0["distanceToArrival"], 32);
	assert_eq!(first.0["services"], json!(["Universal Cartographics"]));
	assert_eq!(first.1["landingPads"][2], "eddn-fixture");
	assert_eq!(
		first.1["distanceToArrival"][0],
		"2026-01-01T00:00:00.000000000Z"
	);
	assert_eq!(
		first.1["distanceToArrival"][2],
		"backfill:stations:synthetic-backfill"
	);
	assert_eq!(walk(&mut db, &Stations).await?.chunks, 0);
	sqlx::query("DELETE FROM edda_galaxy.backfill_toast_cursor WHERE extractor='stations'")
		.execute(&mut db)
		.await?;
	assert_eq!(walk(&mut db, &Stations).await?.systems, 1);
	assert_eq!(station_entity(&mut db, "42").await?, first);
	db.close().await?;
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL station forward-path proof"]
async fn stations_follow_reconciled_systems_through_ingestion_and_repack() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = fixture(&pg).await?;
	let mut db = database.connect().await?;
	ingest(&mut db, &[station_system(42), station_system(43)]).await?;
	forget_station_fields(&mut db).await?;
	// The moved member supplies only a newer distance. It inherits pads and
	// services, while the sibling moves solely because its chunk is repacked.
	let mut update = system(42);
	update["date"] = json!("2026-02-01T00:00:00Z");
	update["stations"] =
		json!([{"id":42,"updateTime":"2026-02-01T00:00:00Z","distanceToArrival":128}]);
	edda_galaxy::ingest_spansh_chunk(&mut db, std::slice::from_ref(&update), "synthetic-update")
		.await?;
	assert!(
		edda_galaxy::ingest_spansh_chunk(&mut db, &[update], "synthetic-replay")
			.await?
			.duplicate
	);
	for (key, distance) in [("42", 128), ("43", 32)] {
		let (data, stamps) = station_entity(&mut db, key).await?;
		assert_eq!(data["landingPads"]["large"], 4);
		assert_eq!(data["services"], json!(["Universal Cartographics"]));
		assert_eq!(data["distanceToArrival"], distance);
		assert_eq!(stamps["landingPads"][0], "2026-01-01T00:00:00.000000000Z");
		assert_eq!(stamps["landingPads"][2], "synthetic-backfill");
		assert_eq!(
			stamps["distanceToArrival"][2],
			if key == "42" {
				"synthetic-update"
			} else {
				"synthetic-backfill"
			}
		);
	}
	db.close().await?;
	pg.stop().await?;
	Ok(())
}

struct Visit;
impl Extractor for Visit {
	const NAME: &'static str = "visit";
	const REVISION: i32 = 1;

	async fn write(&self, db: &mut PgConnection, systems: &[System<'_>]) -> Result<()> {
		let addresses: Vec<_> = systems.iter().map(|system| system.address).collect();
		sqlx::query("INSERT INTO public.visits(address) SELECT unnest($1::text[])")
			.bind(addresses)
			.execute(db)
			.await?;
		Ok(())
	}
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL backfill proof"]
async fn toast_order_survives_refs_change_and_resume() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = fixture(&pg).await?;
	let mut db = database.connect().await?;
	sqlx::query(
		"CREATE TABLE public.visits(visit bigint GENERATED ALWAYS AS IDENTITY, address text UNIQUE)",
	)
	.execute(&mut db)
	.await?;
	for address in 1..=8 {
		let mut record = system(address);
		if address > 2 {
			record["sample"] = json!(sample(address));
		}
		if address == 8 {
			ingest(&mut db, &[record, system(9)]).await?;
		} else {
			ingest(&mut db, &[record]).await?;
		}
	}
	let (hash, value_id): (String, i64) = sqlx::query_as(
		"SELECT c.hash, pg_column_toast_chunk_id(c.payload)::bigint
		 FROM edda_galaxy.system_record_chunk c JOIN edda_galaxy.system_record_location s ON s.chunk=c.hash
		 WHERE s.address='8'",
	)
	.fetch_one(&mut db)
	.await?;
	sqlx::query("INSERT INTO edda_galaxy.backfill_cursor(extractor,shard,revision,last_hash,chunks) VALUES('visit',0,1,$1,1)")
		.bind(&hash).execute(&mut db).await?;
	let error = prepare::<Visit>(&mut db, None, false).await.unwrap_err();
	assert!(
		error
			.to_string()
			.contains("hash-order backfill cursor exists for visit")
	);
	assert_eq!(progress(&mut db).await?[0]["last_hash"], hash);
	sqlx::query("DELETE FROM edda_galaxy.backfill_cursor WHERE extractor='visit'")
		.execute(&mut db)
		.await?;

	prepare::<Visit>(&mut db, None, false).await?;
	assert_eq!(batch(&mut db, &Visit, 0, 3, None).await?.unwrap().chunks, 3);
	// Change the heap tuple of a still-live, not-yet-visited chunk.
	let mut writer = database.connect().await?;
	sqlx::raw_sql(
		"BEGIN; DELETE FROM edda_galaxy.system_record_location WHERE address='9';
		UPDATE edda_galaxy.system_record_chunk SET refs=refs-1 WHERE hash IN
			(SELECT chunk FROM edda_galaxy.system_record_location WHERE address='8'); COMMIT",
	)
	.execute(&mut writer)
	.await?;
	let current_id: i64 = sqlx::query_scalar(
		"SELECT pg_column_toast_chunk_id(payload)::bigint FROM edda_galaxy.system_record_chunk WHERE hash=$1",
	)
	.bind(&hash)
	.fetch_one(&mut writer)
	.await?;
	assert_eq!(current_id, value_id);
	// Retire the next listed chunk other than the one whose refs changed.
	let retired: String = sqlx::query_scalar(
		"SELECT hash FROM pg_temp.edda_backfill_work WHERE hash<>$1
		 ORDER BY value_id, hash OFFSET 3 LIMIT 1",
	)
	.bind(&hash)
	.fetch_one(&mut db)
	.await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
		"BEGIN; DELETE FROM edda_galaxy.system_record_location WHERE chunk='{retired}';
		UPDATE edda_galaxy.system_record_chunk SET refs=0 WHERE hash='{retired}'; COMMIT"
	)))
	.execute(&mut writer)
	.await?;
	assert_eq!(batch(&mut db, &Visit, 0, 2, None).await?.unwrap().chunks, 1);
	db.close().await?;

	let mut db = database.connect().await?;
	assert_eq!(walk(&mut db, &Visit).await?.chunks, 3);
	let expected: Vec<String> = sqlx::query_scalar(
		"SELECT s.address FROM edda_galaxy.system_record_location s
		 JOIN edda_galaxy.system_record_chunk c ON c.hash=s.chunk
		 ORDER BY coalesce(pg_column_toast_chunk_id(c.payload)::bigint,0), c.hash COLLATE \"C\"",
	)
	.fetch_all(&mut db)
	.await?;
	let visited: Vec<String> =
		sqlx::query_scalar("SELECT address FROM public.visits ORDER BY visit")
			.fetch_all(&mut db)
			.await?;
	assert_eq!(visited, expected);
	assert_eq!(visited.len(), 7);
	assert_ne!(visited, {
		sqlx::query_scalar::<_, String>(
			"SELECT address FROM edda_galaxy.system_record_location ORDER BY chunk",
		)
		.fetch_all(&mut db)
		.await?
	});
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL backfill proof"]
async fn toast_order_handles_high_and_wrapped_value_ids() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = fixture(&pg).await?;
	let mut db = database.connect().await?;
	sqlx::query(
		"CREATE TABLE public.visits(visit bigint GENERATED ALWAYS AS IDENTITY, address text UNIQUE)",
	)
	.execute(&mut db)
	.await?;
	db.close().await?;
	// Move the OID counter near its end so new TOAST values use IDs above
	// 2^31, then wrap to the first normal OID.
	pg.stop().await?;
	let status = std::process::Command::new(pg.bin_dir().join("pg_resetwal"))
		.env_clear()
		.arg("-o")
		.arg("4294967292")
		.arg("-D")
		.arg(pg.data_dir())
		.status()?;
	assert!(status.success());
	pg.start_stopped().await?;
	let mut db = database.connect().await?;
	for address in 1..=8 {
		let mut record = system(address);
		record["sample"] = json!(sample(address));
		ingest(&mut db, &[record]).await?;
	}
	let ids: Vec<i64> = sqlx::query_scalar(
		"SELECT pg_column_toast_chunk_id(payload)::bigint FROM edda_galaxy.system_record_chunk ORDER BY 1",
	)
	.fetch_all(&mut db)
	.await?;
	assert_eq!(ids.len(), 8);
	assert!(ids.iter().any(|&id| id < 1 << 28), "{ids:?}");
	assert!(ids.iter().any(|&id| id >= 15 << 28), "{ids:?}");
	assert!(ids.iter().all(|&id| id > 0 && id < 1 << 32), "{ids:?}");

	// A single high shard sees only values above 15 * 2^28.
	prepare::<Visit>(&mut db, Some(15), false).await?;
	let mut high = 0;
	while let Some(result) = batch(&mut db, &Visit, 15, 16, None).await? {
		high += result.chunks;
	}
	let expected_high = ids.iter().filter(|&&id| id >= 15 << 28).count();
	assert_eq!(usize::try_from(high)?, expected_high);
	// The unsharded walk visits the rest once, in unsigned value-ID order.
	assert_eq!(
		usize::try_from(walk(&mut db, &Visit).await?.chunks)?,
		8 - expected_high
	);
	let visited: i64 = sqlx::query_scalar("SELECT count(DISTINCT address) FROM public.visits")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(visited, 8);
	let order: Vec<i64> = sqlx::query_scalar(
		"SELECT pg_column_toast_chunk_id(c.payload)::bigint FROM public.visits v
		 JOIN edda_galaxy.system_record_location s ON s.address=v.address
		 JOIN edda_galaxy.system_record_chunk c ON c.hash=s.chunk
		 WHERE pg_column_toast_chunk_id(c.payload)::bigint < 15::bigint << 28 ORDER BY v.visit",
	)
	.fetch_all(&mut db)
	.await?;
	assert!(order.is_sorted());
	pg.stop().await
}

fn sample(address: u64) -> Vec<String> {
	(0..200)
		.map(|part| {
			format!(
				"{:x}",
				Sha256::digest(format!("{address}/{part}").as_bytes())
			)
		})
		.collect()
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL record write lock proof"]
async fn body_value_backfill_queues_between_record_writes() -> Result<()> {
	use edda_galaxy::backfill::BodyValues;

	let mut pg = IsolatedPostgres::start().await?;
	let database = fixture(&pg).await?;
	let mut db = database.connect().await?;
	ingest(&mut db, &[system(42)]).await?;
	prepare::<BodyValues>(&mut db, None, false).await?;
	let mut writer = database.connect().await?;
	let lock = "SELECT pg_advisory_xact_lock(3671360037)";
	let extractor = BodyValues::configured()?;
	let (locked, wait_for_writer) = tokio::sync::oneshot::channel();
	let imports = async {
		let mut first = writer.begin().await?;
		sqlx::query(lock).execute(&mut *first).await?;
		locked.send(()).unwrap();
		loop {
			let waiting: bool = sqlx::query_scalar(
				"SELECT EXISTS(SELECT FROM pg_locks WHERE locktype='advisory'
				 AND database=(SELECT oid FROM pg_database WHERE datname=current_database())
				 AND classid=0 AND objid=3671360037 AND objsubid=1 AND NOT granted)",
			)
			.fetch_one(&mut *first)
			.await?;
			if waiting {
				break;
			}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
		tokio::time::sleep(Duration::from_millis(750)).await;
		first.commit().await?;
		for _ in 0..2 {
			let mut tx = writer.begin().await?;
			sqlx::query(lock).execute(&mut *tx).await?;
			tokio::time::sleep(Duration::from_secs(1)).await;
			tx.commit().await?;
		}
		Ok::<_, anyhow::Error>(())
	};
	let backfill = async {
		wait_for_writer.await?;
		let result = batch(&mut db, &extractor, 0, 1, None).await?.unwrap();
		assert_eq!(result.systems, 1);
		assert!(result.write > Duration::from_millis(500));
		Ok::<_, anyhow::Error>(())
	};
	tokio::time::timeout(Duration::from_secs(10), async {
		tokio::try_join!(imports, backfill)
	})
	.await??;
	pg.stop().await
}
