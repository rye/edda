use anyhow::Result;
use edda_galaxy::backfill::{DryCursor, Extractor, System, backfill_wins, batch, progress};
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

fn shard(hash: &str) -> u8 {
	u8::from_str_radix(&hash[..1], 16).unwrap()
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
	let mut walk = Walk::default();
	for shard in 0..16 {
		while let Some(result) = batch(db, extractor, shard, None).await? {
			walk.chunks += 1;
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
	let hash: String = sqlx::query_scalar("SELECT min(hash) FROM edda_galaxy.baseline_chunk")
		.fetch_one(&mut db)
		.await?;
	let mut dry = DryCursor::default();
	assert!(
		batch(&mut db, &Names::<1>, shard(&hash), Some(&mut dry))
			.await?
			.is_some()
	);
	assert_eq!(progress(&mut db).await?, json!([]));
	// A failed cursor update must also roll back derived writes.
	sqlx::query(
		"ALTER TABLE edda_galaxy.backfill_cursor ADD CONSTRAINT fixture_block_commit CHECK(chunks=0)",
	)
	.execute(&mut db)
	.await?;
	assert!(
		batch(&mut db, &Names::<1>, shard(&hash), None)
			.await
			.is_err()
	);
	assert_eq!(progress(&mut db).await?, json!([]));
	let visits: i64 = sqlx::query_scalar("SELECT coalesce(sum(visits),0) FROM public.fixture")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(visits, 0);
	sqlx::query("ALTER TABLE edda_galaxy.backfill_cursor DROP CONSTRAINT fixture_block_commit")
		.execute(&mut db)
		.await?;
	assert!(
		batch(&mut db, &Names::<1>, shard(&hash), None)
			.await?
			.is_some()
	);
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
	assert!(
		batch(&mut db, &Names::<1>, shard(&hash), None)
			.await
			.is_err()
	);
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
		sqlx::query_scalar("SELECT hash FROM edda_galaxy.baseline_chunk ORDER BY hash")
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
	// The nested importer transaction still holds the baseline advisory lock.
	// This run must read the old committed snapshot without waiting on it.
	assert_eq!(
		tokio::time::timeout(Duration::from_secs(3), walk(&mut db, &Names::<1>))
			.await??
			.systems,
		6
	);
	transaction.commit().await?;
	let remaining: Vec<String> =
		sqlx::query_scalar("SELECT hash FROM edda_galaxy.baseline_chunk WHERE refs<entries")
			.fetch_all(&mut db)
			.await?;
	assert_eq!(remaining.len(), 1);
	assert!(original.contains(&remaining[0]));
	let deleted: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM unnest($1::text[]) planned(hash)
		 WHERE NOT EXISTS (SELECT FROM edda_galaxy.baseline_chunk c WHERE c.hash=planned.hash)",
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
