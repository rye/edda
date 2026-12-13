use super::{DEFAULT_BATCH_SIZE, Extractor, System, batch, prepare, project};
use crate::{PgConnection, migrate_online};
use anyhow::{Result, ensure};
use edda_test_support::IsolatedPostgres;
use flate2::{Compression, write::GzEncoder};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::Connection;
use std::{io::Write, time::Instant};

struct Scan;
impl Extractor for Scan {
	const NAME: &'static str = "scan";
	const REVISION: i32 = 1;

	fn write(
		&self,
		_: &mut PgConnection,
		_: &[System<'_>],
	) -> impl std::future::Future<Output = Result<()>> + Send {
		std::future::ready(Ok(()))
	}
}

const COUNT: u32 = 512;

async fn seed(db: &mut PgConnection) -> Result<()> {
	let sample: Vec<_> = (0_u32..1250)
		.map(|part| format!("{:x}", Sha256::digest(part.to_be_bytes())))
		.collect();
	for address in 1..=COUNT {
		let raw = serde_json::to_vec(&json!([{
			"system":{"id64":address,"sample":sample},
			"stamps":{"":{"v":[["2026-01-01T00:00:00.000000000Z","fixture"]]}}
		}]))?;
		let hash = format!("{:x}", Sha256::digest(&raw));
		let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
		gzip.write_all(&raw)?;
		sqlx::query("INSERT INTO edda_galaxy.baseline_chunk(hash,payload,raw_bytes,raw_system_bytes,entries,refs)
			VALUES($1,$2,$3,$3,1,1)")
			.bind(&hash).bind(gzip.finish()?).bind(i32::try_from(raw.len())?)
			.execute(&mut *db).await?;
		sqlx::query(
			"INSERT INTO edda_galaxy.baseline_system(address,chunk,ordinal) VALUES($1,$2,0)",
		)
		.bind(address.to_string())
		.bind(hash)
		.execute(&mut *db)
		.await?;
	}
	Ok(())
}

// The previous traversal's read and cursor update, using the same codec
// and scan extractor as the storage-order run.
async fn hash_walk(db: &mut PgConnection) -> Result<u32> {
	let mut count = 0;
	for (shard, bounds) in b"0123456789abcdefg".windows(2).enumerate() {
		let shard = i16::try_from(shard)?;
		let mut last = char::from(bounds[0]).to_string();
		let ceiling = char::from(bounds[1]).to_string();
		loop {
			let mut tx = db.begin().await?;
			sqlx::raw_sql("SET LOCAL statement_timeout='5s'; SET LOCAL lock_timeout='500ms'; SET LOCAL idle_in_transaction_session_timeout='15s'")
				.execute(&mut *tx).await?;
			sqlx::query(
				"INSERT INTO edda_galaxy.backfill_cursor(extractor,shard,revision)
				VALUES('scan',$1,1) ON CONFLICT DO NOTHING",
			)
			.bind(shard)
			.execute(&mut *tx)
			.await?;
			let _: Option<String> = sqlx::query_scalar(
				"SELECT last_hash FROM edda_galaxy.backfill_cursor
				WHERE extractor='scan' AND shard=$1 FOR UPDATE",
			)
			.bind(shard)
			.fetch_one(&mut *tx)
			.await?;
			let row = sqlx::query_as(
				"SELECT 0::bigint,c.hash,c.payload,c.raw_bytes,coalesce(m.ordinals,'{}'),coalesce(m.addresses,'{}')
				 FROM (SELECT hash,payload,raw_bytes FROM edda_galaxy.baseline_chunk
				       WHERE hash>$1 AND hash<$2 AND refs>0 ORDER BY hash LIMIT 1) c
				 CROSS JOIN LATERAL (
					SELECT array_agg(ordinal ORDER BY address COLLATE \"C\") AS ordinals,
					       array_agg(address ORDER BY address COLLATE \"C\") AS addresses
					FROM edda_galaxy.baseline_system WHERE chunk=c.hash
				 ) m",
			).bind(&last).bind(&ceiling).fetch_optional(&mut *tx).await?;
			let Some(row): Option<super::ChunkRow> = row else {
				sqlx::query(
					"UPDATE edda_galaxy.backfill_cursor SET complete=true WHERE extractor='scan' AND shard=$1",
				)
				.bind(shard)
				.execute(&mut *tx)
				.await?;
				tx.commit().await?;
				break;
			};
			last.clone_from(&row.1);
			project(
				&mut tx,
				&Scan,
				vec![row],
				true,
				&mut super::Batch::default(),
			)
			.await?;
			sqlx::query("UPDATE edda_galaxy.backfill_cursor SET last_hash=$2,chunks=chunks+1,systems=systems+1
				WHERE extractor='scan' AND shard=$1").bind(shard).bind(&last).execute(&mut *tx).await?;
			tx.commit().await?;
			count += 1;
		}
	}
	Ok(count)
}

async fn heap_key_scan(db: &mut PgConnection) -> Result<()> {
	let start = Instant::now();
	let mut last = (0_i64, String::new());
	let mut count = 0;
	loop {
		let keys: Vec<(i64, String)> = sqlx::query_as(
			"SELECT value_id,hash FROM (
				SELECT coalesce(pg_column_toast_chunk_id(payload)::bigint,0) AS value_id, hash
				FROM edda_galaxy.baseline_chunk WHERE refs>0
			 ) live WHERE (value_id,hash COLLATE \"C\") > ($1,$2)
			 ORDER BY value_id,hash COLLATE \"C\" LIMIT $3",
		)
		.bind(last.0)
		.bind(&last.1)
		.bind(i64::from(DEFAULT_BATCH_SIZE))
		.fetch_all(&mut *db)
		.await?;
		count += u32::try_from(keys.len())?;
		let Some(key) = keys.into_iter().last() else {
			break;
		};
		last = key;
	}
	assert_eq!(count, COUNT);
	println!(
		"Per-batch heap key selection (no payload read): {:?}",
		start.elapsed()
	);
	Ok(())
}

#[tokio::test]
#[ignore = "explicit synthetic I/O throughput measurement"]
async fn compare_hash_and_toast_walk() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	seed(&mut db).await?;
	let (toast, buffers, shuffled, volatility): (i64, i64, bool, String) = sqlx::query_as(
		"SELECT pg_relation_size(reltoastrelid),pg_size_bytes(current_setting('shared_buffers')),
		 (SELECT array_agg(hash ORDER BY hash) <> array_agg(hash ORDER BY pg_column_toast_chunk_id(payload))
		  FROM edda_galaxy.baseline_chunk),
		 (SELECT provolatile::text FROM pg_proc WHERE oid='pg_column_toast_chunk_id(\"any\")'::regprocedure)
		 FROM pg_class WHERE oid='edda_galaxy.baseline_chunk'::regclass",
	).fetch_one(&mut db).await?;
	ensure!(
		toast > buffers && shuffled && volatility == "s",
		"invalid I/O fixture"
	);
	heap_key_scan(&mut db).await?;
	for mode in ["hash", "toast"] {
		db.close().await?;
		pg.stop().await?;
		pg.start_stopped().await?;
		db = database.connect().await?;
		let start = Instant::now();
		let mut preparation = std::time::Duration::ZERO;
		let count = if mode == "hash" {
			hash_walk(&mut db).await?
		} else {
			sqlx::query("TRUNCATE edda_galaxy.backfill_cursor")
				.execute(&mut db)
				.await?;
			prepare::<Scan>(&mut db, None, false).await?;
			preparation = start.elapsed();
			let mut count = 0;
			for shard in 0..16 {
				while let Some(result) =
					batch(&mut db, &Scan, shard, DEFAULT_BATCH_SIZE, None).await?
				{
					count += result.chunks;
				}
			}
			count
		};
		assert_eq!(count, COUNT);
		println!(
			"{mode}: {:.1} chunks/s, {count} chunks, TOAST {toast} bytes, shared_buffers {buffers} bytes, setup {preparation:?}",
			f64::from(count) / start.elapsed().as_secs_f64()
		);
	}
	pg.stop().await
}
