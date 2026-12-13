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
/// Deploy the forward path to every baseline writer before backfilling. Chunk
/// hashes are content digests, so the chunk that receives a rewritten or
/// repacked system can sort behind the cursor, and the walk then never visits
/// that system again. The forward path must therefore project the whole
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
	/// baseline storage. Dry runs never invoke this method.
	fn write(
		&self,
		db: &mut PgConnection,
		systems: &[System<'_>],
	) -> impl Future<Output = Result<()>> + Send;
}

/// Shared field precedence for a backfill with a locked current row.
/// At equal observation times a forward row wins. For two backfilled rows,
/// use the baseline's canonical hash tie-breaker. Times must use the chunk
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

/// Error context for a batch that waited the full 15 seconds for the baseline
/// write lock. The batch published nothing, so its chunk can be retried.
#[derive(Debug)]
pub struct BaselineBusy;

impl std::fmt::Display for BaselineBusy {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("baseline write lock stayed busy for 15 seconds")
	}
}

#[derive(Default)]
pub struct DryCursor(Option<String>);

type ChunkRow = (String, Vec<u8>, i32, Vec<i32>, Vec<String>);

pub struct Batch {
	pub systems: u32,
	pub missing_mass: u64,
	pub compressed_bytes: usize,
	/// Decoded size of the whole chunk, including stale entries.
	pub decoded_bytes: usize,
	/// Cursor resume and the chunk and membership read.
	pub read: Duration,
	pub decode: Duration,
	pub write: Duration,
}

/// Process at most one chunk. Sixteen disjoint ranges allow parallel workers
/// without sharing cursor locks. A dry run keeps its cursor in memory.
/// # Errors
/// Returns an error on schema, database, decode, or extractor failure.
pub async fn batch<E: Extractor>(
	db: &mut PgConnection,
	extractor: &E,
	shard: u8,
	mut dry: Option<&mut DryCursor>,
) -> Result<Option<Batch>> {
	let hex = b"0123456789abcdefg";
	ensure!(shard < 16, "invalid backfill shard");
	let revision = extractor.revision();
	ensure!(revision > 0, "invalid backfill revision");
	let floor = char::from(hex[usize::from(shard)]).to_string();
	let ceiling = char::from(hex[usize::from(shard) + 1]).to_string();
	let start = Instant::now();
	let mut tx = db.begin().await?;
	if dry.is_some() {
		sqlx::query("SET TRANSACTION READ ONLY")
			.execute(&mut *tx)
			.await?;
	}
	sqlx::raw_sql("SET LOCAL statement_timeout='5s'; SET LOCAL lock_timeout='500ms'; SET LOCAL idle_in_transaction_session_timeout='15s'")
		.execute(&mut *tx).await?;
	let shard = i16::from(shard);
	let last = if let Some(cursor) = &dry {
		cursor.0.clone()
	} else {
		let (last, complete) = resume::<E>(&mut tx, shard, revision).await?;
		if complete {
			tx.commit().await?;
			return Ok(None);
		}
		last
	};
	let row = read_next_chunk(&mut tx, last.as_deref().unwrap_or(&floor), &ceiling).await?;
	let Some((hash, payload, decoded_bytes, ordinals, addresses)) = row else {
		if dry.is_none() {
			sqlx::query(
				"UPDATE edda_galaxy.backfill_cursor SET complete=true WHERE extractor=$1 AND shard=$2",
			)
			.bind(E::NAME)
			.bind(shard)
			.execute(&mut *tx)
			.await?;
		}
		tx.commit().await?;
		return Ok(None);
	};
	let compressed_bytes = payload.len();
	let read = start.elapsed();
	let start = Instant::now();
	let records = tokio::task::spawn_blocking(move || chunks::decode(&payload)).await??;
	let mut systems = Vec::with_capacity(addresses.len());
	for (ordinal, address) in ordinals.into_iter().zip(&addresses) {
		let record = records
			.get(usize::try_from(ordinal)?)
			.context("invalid live baseline ordinal")?;
		ensure!(
			id(&record.system["id64"])? == *address,
			"baseline membership address mismatch"
		);
		systems.push(System {
			address,
			record: &record.system,
			stamps: &record.stamps,
		});
	}
	let count = u32::try_from(systems.len())?;
	let decode = start.elapsed();
	let start = Instant::now();
	let missing_mass = if dry.is_none() {
		if E::STABLE_MEMBERSHIP {
			recheck_membership(&mut tx, &hash, &addresses, &mut systems).await?;
		}
		let missing_mass = extractor
			.write_with_missing_mass_count(&mut tx, &systems)
			.await?;
		sqlx::query("UPDATE edda_galaxy.backfill_cursor SET last_hash=$3,chunks=chunks+1,systems=systems+$4 WHERE extractor=$1 AND shard=$2")
			.bind(E::NAME).bind(shard).bind(&hash).bind(i64::from(count)).execute(&mut *tx).await?;
		missing_mass
	} else {
		0
	};
	tx.commit().await?;
	if let Some(cursor) = dry.as_mut() {
		cursor.0 = Some(hash);
	}
	Ok(Some(Batch {
		systems: count,
		missing_mass,
		compressed_bytes,
		decoded_bytes: usize::try_from(decoded_bytes)?,
		read,
		decode,
		write: if dry.is_none() {
			start.elapsed()
		} else {
			Duration::ZERO
		},
	}))
}

async fn read_next_chunk(
	db: &mut PgConnection,
	after: &str,
	ceiling: &str,
) -> Result<Option<ChunkRow>> {
	// Payload and membership use the same statement snapshot. A deletion before
	// that snapshot simply leaves no candidate at the old hash.
	Ok(sqlx::query_as(
		"SELECT c.hash,c.payload,c.raw_bytes,coalesce(m.ordinals,'{}'),coalesce(m.addresses,'{}')
		 FROM (SELECT hash,payload,raw_bytes FROM edda_galaxy.baseline_chunk
		       WHERE hash > $1 AND hash < $2 AND refs > 0 ORDER BY hash LIMIT 1) c
		 CROSS JOIN LATERAL (
			SELECT array_agg(ordinal ORDER BY address COLLATE \"C\") AS ordinals,
			       array_agg(address ORDER BY address COLLATE \"C\") AS addresses
			FROM edda_galaxy.baseline_system WHERE chunk=c.hash
		 ) m",
	)
	.bind(after)
	.bind(ceiling)
	.fetch_optional(db)
	.await?)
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
	// The cursor row serializes workers on this shard. Baseline writers never
	// take it, and the chunk read holds no row locks. The advisory lock wait
	// is an active statement, so the idle-in-transaction timeout does not apply.
	sqlx::raw_sql("SET LOCAL lock_timeout='15s'; SET LOCAL statement_timeout='16s'")
		.execute(&mut *db)
		.await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(chunks::BASELINE_WRITE_LOCK)
		.execute(&mut *db)
		.await
		.map_err(|error| {
			let busy = error
				.as_database_error()
				.and_then(sqlx::error::DatabaseError::code)
				.is_some_and(|code| code == "55P03");
			let error = anyhow::Error::from(error);
			if busy {
				error.context(BaselineBusy)
			} else {
				error
			}
		})?;
	sqlx::raw_sql("SET LOCAL lock_timeout='500ms'; SET LOCAL statement_timeout='5s'")
		.execute(&mut *db)
		.await?;
	let live: std::collections::BTreeSet<String> = sqlx::query_scalar(
		"SELECT address FROM edda_galaxy.baseline_system WHERE chunk=$1 AND address=ANY($2)",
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
) -> Result<(Option<String>, bool)> {
	sqlx::query(
		"INSERT INTO edda_galaxy.backfill_cursor AS c(extractor,shard,revision) VALUES ($1,$2,$3)
		 ON CONFLICT (extractor,shard) DO UPDATE
		 SET revision=excluded.revision,last_hash=NULL,chunks=0,systems=0,complete=false
		 WHERE c.revision / $4 < excluded.revision / $4
			OR (c.revision / $4 = excluded.revision / $4 AND c.revision <> excluded.revision)",
	)
	.bind(E::NAME)
	.bind(shard)
	.bind(expected_revision)
	.bind(E::CONFIGURATION_RADIX)
	.execute(&mut *db)
	.await?;
	let (revision, last, complete): (i32, Option<String>, bool) = sqlx::query_as(
		"SELECT revision,last_hash,complete FROM edda_galaxy.backfill_cursor WHERE extractor=$1 AND shard=$2 FOR UPDATE")
		.bind(E::NAME).bind(shard).fetch_one(db).await?;
	ensure!(
		revision == expected_revision,
		"backfill binary has an older extractor revision"
	);
	Ok((last, complete))
}

/// # Errors
/// Returns an error if the database cannot report backfill progress.
pub async fn progress(db: &mut PgConnection) -> Result<Value> {
	let readable: bool = sqlx::query_scalar(
		"SELECT coalesce(has_table_privilege(to_regclass('edda_galaxy.backfill_cursor'),'SELECT'),false)",
	)
	.fetch_one(&mut *db)
	.await?;
	if !readable {
		return Ok(Value::Array(Vec::new()));
	}
	Ok(sqlx::query_scalar(
		"SELECT coalesce(jsonb_agg(to_jsonb(c) ORDER BY extractor, shard),'[]') FROM edda_galaxy.backfill_cursor c",
	).fetch_one(db).await?)
}
