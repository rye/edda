//! Bounded, resumable traversal of retained Spansh records.
use crate::{PgConnection, Precedence, chunks, id, observation_precedence};
pub use crate::{body_values::BodyValues, signals::BodySignals, stations::Stations};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sqlx::Connection;
use std::{
	collections::BTreeMap,
	future::Future,
	time::{Duration, Instant},
};

/// Reserved prefix for field provenance written by an extractor.
pub(crate) const SOURCE_PREFIX: &str = "backfill:";

/// A live system and the winning stamps for its retained fields.
pub struct System<'a> {
	pub address: &'a str,
	pub record: &'a Value,
	/// Escaped field paths as used by the chunk codec, mapped to
	/// `[normalized observation time, source hash]`.
	pub stamps: &'a BTreeMap<String, Value>,
}

/// One projection over retained systems.
///
/// Deploy the forward path to every record writer before backfilling. The
/// work list includes only chunks live when it was built. A rewritten or
/// repacked system can also sort behind a saved cursor (TOAST OIDs can wrap
/// and be reused). The forward path must therefore project the whole
/// reconciled record of every system whose membership changes, both in an
/// ingested chunk and in a compaction repack, not only the fields of the
/// incoming dump record. A retained field that wins reconciliation is otherwise
/// lost for good. A finished range is never revisited, for the same reason.
///
/// Writes must use guarded upserts, including tombstones where needed. Use a
/// row lock or atomic conflict predicate to compare with forward writes, and
/// acquire derived row locks in the same order in both paths.
pub trait Extractor {
	const NAME: &'static str;
	const REVISION: i32;
	/// Revisions encode code changes above this radix and runtime configuration
	/// below it. A configuration change resets cursors in either direction; an
	/// older code revision is still refused.
	const CONFIGURATION_RADIX: i32 = 1;
	const STABLE_MEMBERSHIP: bool = false;

	fn revision(&self) -> i32 {
		Self::REVISION
	}

	fn write_with_missing_mass_count(
		&self,
		db: &mut PgConnection,
		systems: &[System<'_>],
	) -> impl Future<Output = Result<u64>> + Send {
		let write = self.write(db, systems);
		async move {
			write.await?;
			Ok(0)
		}
	}

	/// Project one chunk's live systems within the cursor transaction. The slice
	/// is sorted by decimal address, using byte order. Do not commit or modify
	/// record storage. Dry runs never invoke this method.
	fn write(
		&self,
		db: &mut PgConnection,
		systems: &[System<'_>],
	) -> impl Future<Output = Result<()>> + Send;
}

/// Shared field precedence for a backfill with a locked current row.
/// At equal observation times a forward row wins. For two backfilled rows,
/// use the record's canonical hash tie-breaker. Times must use the chunk
/// codec's normalized representation.
#[must_use]
pub fn backfill_wins(
	time: &str,
	value: &Value,
	stored_time: &str,
	stored_value: &Value,
	stored_forward: bool,
) -> bool {
	!(stored_forward && time == stored_time)
		&& observation_precedence(time, value, stored_time, stored_value) == Precedence::Incoming
}

/// Error context for a batch that waited the full 15 seconds for the record
/// write lock. The batch published nothing and can be retried.
#[derive(Debug)]
pub struct RecordsBusy;

impl std::fmt::Display for RecordsBusy {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("record write lock stayed busy for 15 seconds")
	}
}

pub const DEFAULT_BATCH_SIZE: u8 = 16;
pub const MAX_BATCH_SIZE: u8 = 64;

#[derive(Default)]
pub struct DryCursor((i64, String));

type ChunkRow = (
	i64,
	String,
	Option<Vec<u8>>,
	Option<i32>,
	Vec<i32>,
	Vec<String>,
);

#[derive(Default)]
pub struct Batch {
	pub chunks: u32,
	pub systems: u32,
	pub missing_mass: u64,
	pub compressed_bytes: usize,
	/// Decoded size of the whole chunks, including stale entries.
	pub decoded_bytes: usize,
	/// Cursor resume and the chunk and membership read.
	pub read: Duration,
	pub decode: Duration,
	pub write: Duration,
}

/// Snapshot the current live chunk keys in a connection-local work list.
/// Rebuild on each invocation, including resume, using the same connection
/// for the subsequent batches. No payloads are detoasted or copied here.
///
/// # Errors
/// Returns an error if PostgreSQL lacks TOAST pointer inspection, the schema
/// is missing, a hash-order cursor needs resetting, or work-list setup fails.
pub async fn prepare<E: Extractor>(
	db: &mut PgConnection,
	shard: Option<u8>,
	dry: bool,
) -> Result<()> {
	ensure!(
		shard.is_none_or(|shard| shard < 16),
		"invalid backfill shard"
	);
	let mut tx = db.begin().await?;
	sqlx::raw_sql("SET LOCAL statement_timeout='60s'; SET LOCAL lock_timeout='500ms'")
		.execute(&mut *tx)
		.await?;
	let supported: bool =
		sqlx::query_scalar("SELECT current_setting('server_version_num')::integer >= 170000")
			.fetch_one(&mut *tx)
			.await?;
	ensure!(
		supported,
		"TOAST-order backfill requires PostgreSQL 17 or later"
	);
	if !dry {
		let legacy: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT FROM edda_galaxy.backfill_cursor WHERE extractor=$1)",
		)
		.bind(E::NAME)
		.fetch_one(&mut *tx)
		.await?;
		ensure!(
			!legacy,
			"hash-order backfill cursor exists for {}; stop its workers and DELETE FROM edda_galaxy.backfill_cursor WHERE extractor = '{}'; then restart the backfill",
			E::NAME,
			E::NAME
		);
		let installed: bool = sqlx::query_scalar(
			"SELECT to_regclass('edda_galaxy.backfill_toast_cursor') IS NOT NULL",
		)
		.fetch_one(&mut *tx)
		.await?;
		ensure!(installed, "TOAST-order backfill requires migration 0056");
	}
	sqlx::raw_sql(
		"DROP TABLE IF EXISTS pg_temp.edda_backfill_work;
		 CREATE TEMP TABLE edda_backfill_work (
			value_id bigint NOT NULL, hash text COLLATE \"C\" NOT NULL, raw_bytes integer NOT NULL,
			PRIMARY KEY (value_id, hash)
		 )",
	)
	.execute(&mut *tx)
	.await?;
	let (floor, ceiling) = shard.map_or((0, 1_i64 << 32), shard_bounds);
	sqlx::query(
		"INSERT INTO pg_temp.edda_backfill_work(value_id, hash, raw_bytes)
		 SELECT value_id, hash, raw_bytes
		 FROM (
			SELECT coalesce(pg_column_toast_chunk_id(payload)::bigint,0) AS value_id, hash, raw_bytes
			FROM edda_galaxy.system_record_chunk WHERE refs>0
		 ) live
		 WHERE value_id >= $1 AND value_id < $2
		 ORDER BY value_id, hash COLLATE \"C\"",
	)
	.bind(floor)
	.bind(ceiling)
	.execute(&mut *tx)
	.await?;
	sqlx::query("ANALYZE pg_temp.edda_backfill_work")
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(())
}

fn shard_bounds(shard: u8) -> (i64, i64) {
	let floor = i64::from(shard) << 28;
	(floor, floor + (1 << 28))
}

/// Process up to `size` work-list entries after [prepare]. Sixteen disjoint
/// value-ID ranges allow parallel workers without sharing cursor locks.
/// A dry run keeps its cursor in memory.
///
/// # Errors
/// Returns an error on schema, database, decode, or extractor failure.
pub async fn batch<E: Extractor>(
	db: &mut PgConnection,
	extractor: &E,
	shard: u8,
	size: u8,
	dry: Option<&mut DryCursor>,
) -> Result<Option<Batch>> {
	ensure!(shard < 16, "invalid backfill shard");
	ensure!(
		(1..=MAX_BATCH_SIZE).contains(&size),
		"invalid backfill batch size"
	);
	let revision = extractor.revision();
	ensure!(revision > 0, "invalid backfill revision");
	let start = Instant::now();
	let mut tx = db.begin().await?;
	if dry.is_some() {
		sqlx::query("SET TRANSACTION READ ONLY")
			.execute(&mut *tx)
			.await?;
	}
	sqlx::raw_sql("SET LOCAL statement_timeout='5s'; SET LOCAL lock_timeout='500ms'; SET LOCAL idle_in_transaction_session_timeout='15s'")
		.execute(&mut *tx).await?;
	let last = if let Some(cursor) = &dry {
		cursor.0.clone()
	} else {
		let (_, value_id, hash, complete) =
			resume::<E>(&mut tx, i16::from(shard), revision).await?;
		if complete {
			tx.commit().await?;
			return Ok(None);
		}
		(value_id, hash)
	};
	let (floor, ceiling) = shard_bounds(shard);
	let rows = read_next_chunks(&mut tx, &last, floor, ceiling, size).await?;
	let Some((value_id, hash, ..)) = rows.last() else {
		if dry.is_none() {
			sqlx::query(
				"UPDATE edda_galaxy.backfill_toast_cursor SET complete=true WHERE extractor=$1 AND shard=$2",
			)
			.bind(E::NAME)
			.bind(i16::from(shard))
			.execute(&mut *tx)
			.await?;
		}
		tx.commit().await?;
		return Ok(None);
	};
	let last = (*value_id, hash.clone());
	let mut result = Batch {
		read: start.elapsed(),
		..Batch::default()
	};
	project::<E>(&mut tx, extractor, rows, dry.is_none(), &mut result).await?;
	let write_start = Instant::now();
	if dry.is_none() {
		sqlx::query(
			"UPDATE edda_galaxy.backfill_toast_cursor
			 SET last_value_id=$3,last_hash=$4,chunks=chunks+$5,systems=systems+$6
			 WHERE extractor=$1 AND shard=$2",
		)
		.bind(E::NAME)
		.bind(i16::from(shard))
		.bind(last.0)
		.bind(&last.1)
		.bind(i64::from(result.chunks))
		.bind(i64::from(result.systems))
		.execute(&mut *tx)
		.await?;
	}
	tx.commit().await?;
	if let Some(cursor) = dry {
		cursor.0 = last;
	} else {
		result.write += write_start.elapsed();
	}
	Ok(Some(result))
}

async fn project<E: Extractor>(
	db: &mut PgConnection,
	extractor: &E,
	rows: Vec<ChunkRow>,
	write: bool,
	batch: &mut Batch,
) -> Result<()> {
	let start = Instant::now();
	let decoded = tokio::task::spawn_blocking(move || decode_batch(rows)).await??;
	batch.decode = start.elapsed();
	let write_start = Instant::now();
	if write && E::STABLE_MEMBERSHIP && !decoded.is_empty() {
		lock_membership(db).await?;
	}
	for chunk in &decoded {
		batch.chunks += 1;
		batch.compressed_bytes += chunk.compressed_bytes;
		batch.decoded_bytes += chunk.decoded_bytes;
		let mut systems = chunk.systems()?;
		batch.systems += u32::try_from(systems.len())?;
		if write {
			if E::STABLE_MEMBERSHIP {
				recheck_membership(db, &chunk.hash, &chunk.addresses, &mut systems).await?;
			}
			batch.missing_mass += extractor
				.write_with_missing_mass_count(db, &systems)
				.await?;
		}
	}
	if write {
		batch.write = write_start.elapsed();
	}
	Ok(())
}

struct DecodedChunk {
	hash: String,
	records: Vec<chunks::Record>,
	ordinals: Vec<i32>,
	addresses: Vec<String>,
	compressed_bytes: usize,
	decoded_bytes: usize,
}

impl DecodedChunk {
	fn systems(&self) -> Result<Vec<System<'_>>> {
		self.ordinals
			.iter()
			.zip(&self.addresses)
			.map(|(&ordinal, address)| {
				let record = self
					.records
					.get(usize::try_from(ordinal)?)
					.context("invalid live record ordinal")?;
				ensure!(
					id(&record.system["id64"])? == *address,
					"record membership address mismatch"
				);
				Ok(System {
					address,
					record: &record.system,
					stamps: &record.stamps,
				})
			})
			.collect()
	}
}

fn decode_batch(rows: Vec<ChunkRow>) -> Result<Vec<DecodedChunk>> {
	let mut decoded = Vec::with_capacity(rows.len());
	for (_, hash, payload, raw_bytes, ordinals, addresses) in rows {
		if let Some(payload) = payload {
			decoded.push(DecodedChunk {
				hash,
				records: chunks::decode(&payload)?,
				ordinals,
				addresses,
				compressed_bytes: payload.len(),
				decoded_bytes: usize::try_from(raw_bytes.context("missing chunk size")?)?,
			});
		}
	}
	Ok(decoded)
}

/// Reads the next work-list keys and their live payloads and memberships.
/// Binds: last value ID, last hash, range floor, range ceiling, key limit,
/// decoded byte budget. Run [prepare] on the same connection first.
///
/// Limit sorted keys before touching payloads. The lateral lookup preserves
/// key order and uses the hash PK; payload and membership share a snapshot.
/// Keep keys for deleted or retired rows so the cursor can pass them.
/// The work list orders hashes with `COLLATE "C"`, but the record indexes
/// use the database default collation: each lookup names the default
/// collation explicitly so PostgreSQL can use those indexes instead of
/// scanning `system_record_chunk` and `system_record_location` once per key.
#[doc(hidden)]
pub const READ_NEXT_CHUNKS: &str = "SELECT w.value_id,w.hash,c.payload,c.raw_bytes,coalesce(m.ordinals,'{}'),coalesce(m.addresses,'{}')
	FROM (
		SELECT value_id,hash
		FROM (
			SELECT value_id,hash,sum(raw_bytes) OVER (ORDER BY value_id,hash) AS bytes
			FROM (SELECT value_id,hash,raw_bytes FROM pg_temp.edda_backfill_work
			      WHERE (value_id,hash) > ($1,$2) AND value_id >= $3 AND value_id < $4
			      ORDER BY value_id,hash LIMIT $5) keys
		) sized
		WHERE bytes <= $6 ORDER BY value_id,hash
	) w
	LEFT JOIN LATERAL (
		SELECT payload,raw_bytes FROM edda_galaxy.system_record_chunk
		WHERE hash=w.hash COLLATE \"default\" AND refs>0
		  AND coalesce(pg_column_toast_chunk_id(payload)::bigint,0)=w.value_id
		OFFSET 0
	) c ON true
	LEFT JOIN LATERAL (
		SELECT array_agg(ordinal ORDER BY address COLLATE \"C\") AS ordinals,
		       array_agg(address ORDER BY address COLLATE \"C\") AS addresses
		FROM edda_galaxy.system_record_location WHERE chunk=w.hash COLLATE \"default\" AND c.raw_bytes IS NOT NULL
	) m ON true
	ORDER BY w.value_id,w.hash";

async fn read_next_chunks(
	db: &mut PgConnection,
	last: &(i64, String),
	floor: i64,
	ceiling: i64,
	size: u8,
) -> Result<Vec<ChunkRow>> {
	Ok(sqlx::query_as(READ_NEXT_CHUNKS)
		.bind(last.0)
		.bind(&last.1)
		.bind(floor)
		.bind(ceiling)
		.bind(i64::from(size))
		.bind(i64::try_from(chunks::MAX_DECODED)?)
		.fetch_all(db)
		.await?)
}

async fn lock_membership(db: &mut PgConnection) -> Result<()> {
	// The cursor row serializes workers on this shard. Record writers never
	// take it, and the chunk reads hold no row locks. The advisory lock wait
	// is an active statement, so the idle-in-transaction timeout does not apply.
	sqlx::raw_sql("SET LOCAL lock_timeout='15s'; SET LOCAL statement_timeout='16s'")
		.execute(&mut *db)
		.await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(chunks::RECORD_WRITE_LOCK)
		.execute(&mut *db)
		.await
		.map_err(|error| {
			let busy = error
				.as_database_error()
				.and_then(sqlx::error::DatabaseError::code)
				.is_some_and(|code| code == "55P03");
			let error = anyhow::Error::from(error);
			if busy {
				error.context(RecordsBusy)
			} else {
				error
			}
		})?;
	sqlx::raw_sql("SET LOCAL lock_timeout='500ms'; SET LOCAL statement_timeout='5s'")
		.execute(&mut *db)
		.await?;
	Ok(())
}

// Sparse deletions leave no row for a stale backfill to compare. Serialize
// with value writers and recheck membership after decoding. A system that
// moved in the meantime was projected by the writer.
async fn recheck_membership(
	db: &mut PgConnection,
	hash: &str,
	addresses: &[String],
	systems: &mut Vec<System<'_>>,
) -> Result<()> {
	let live: std::collections::BTreeSet<String> = sqlx::query_scalar(
		"SELECT address FROM edda_galaxy.system_record_location WHERE chunk=$1 AND address=ANY($2)",
	)
	.bind(hash)
	.bind(addresses)
	.fetch_all(db)
	.await?
	.into_iter()
	.collect();
	systems.retain(|system| live.contains(system.address));
	Ok(())
}

async fn resume<E: Extractor>(
	db: &mut PgConnection,
	shard: i16,
	expected_revision: i32,
) -> Result<(i32, i64, String, bool)> {
	sqlx::query(
		"INSERT INTO edda_galaxy.backfill_toast_cursor AS c(extractor,shard,revision) VALUES ($1,$2,$3)
		 ON CONFLICT (extractor,shard) DO UPDATE
		 SET revision=excluded.revision,last_value_id=0,last_hash='',chunks=0,systems=0,complete=false
		 WHERE c.revision / $4 < excluded.revision / $4
			OR (c.revision / $4 = excluded.revision / $4 AND c.revision <> excluded.revision)",
	)
	.bind(E::NAME)
	.bind(shard)
	.bind(expected_revision)
	.bind(E::CONFIGURATION_RADIX)
	.execute(&mut *db)
	.await?;
	let cursor: (i32, i64, String, bool) = sqlx::query_as(
		"SELECT revision,last_value_id,last_hash,complete FROM edda_galaxy.backfill_toast_cursor WHERE extractor=$1 AND shard=$2 FOR UPDATE")
		.bind(E::NAME).bind(shard).fetch_one(db).await?;
	ensure!(
		cursor.0 == expected_revision,
		"backfill binary has an older extractor revision"
	);
	Ok(cursor)
}

/// # Errors
/// Returns an error if the database cannot report backfill progress.
pub async fn progress(db: &mut PgConnection) -> Result<Value> {
	let mut rows = Vec::new();
	for relation in [
		"edda_galaxy.backfill_toast_cursor",
		"edda_galaxy.backfill_cursor",
	] {
		let readable: bool = sqlx::query_scalar(
			"SELECT coalesce(has_table_privilege(to_regclass($1),'SELECT'),false)",
		)
		.bind(relation)
		.fetch_one(&mut *db)
		.await?;
		if readable {
			let query = format!("SELECT to_jsonb(c) FROM {relation} c ORDER BY extractor,shard");
			rows.extend(
				sqlx::query_scalar::<_, Value>(sqlx::AssertSqlSafe(query))
					.fetch_all(&mut *db)
					.await?,
			);
		}
	}
	Ok(Value::Array(rows))
}

#[cfg(test)]
mod measurement;
