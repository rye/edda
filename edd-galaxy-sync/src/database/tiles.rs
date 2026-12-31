//! Generations of galaxy explorer tiles. One builder at a time holds [`lock`].
use super::{Connection, coverage};
use crate::explorer_tiles::Stop;
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use edd_galaxy::explorer::{
	Encoded, FORMAT, MAX_PAYLOAD_BYTES, TileId, v2,
	v3::{self, UnscannedCheck},
};
use futures_util::TryStreamExt;
use serde::Serialize;
use serde_json::Value;
use sqlx::{Connection as _, Row};
use std::ops::{ControlFlow, Range};

const DELETE_BATCH_TILES: i64 = 2000;

pub(crate) async fn exists(db: &mut Connection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT to_regclass('edda_galaxy.explorer_generation') IS NOT NULL
			AND to_regclass('edda_galaxy.explorer_tile') IS NOT NULL",
	)
	.fetch_one(db)
	.await?)
}

/// Whether this connection now is the only builder. It stays so until it
/// unlocks or disconnects.
pub(crate) async fn lock(db: &mut Connection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT pg_try_advisory_lock(hashtextextended('edda_galaxy.explorer_tiles', 0))",
	)
	.fetch_one(db)
	.await?)
}

/// Gives the lock of [`lock`] back now. Closing the connection does that too, but a
/// moment later, so that the next build could still be refused.
pub(crate) async fn unlock(db: &mut Connection) -> Result<()> {
	sqlx::query("SELECT pg_advisory_unlock(hashtextextended('edda_galaxy.explorer_tiles', 0))")
		.execute(db)
		.await?;
	Ok(())
}

/// Whether any connection is the builder.
pub(crate) async fn is_locked(db: &mut Connection) -> Result<bool> {
	Ok(sqlx::query_scalar(
		"SELECT EXISTS (SELECT FROM pg_locks,
				hashtextextended('edda_galaxy.explorer_tiles', 0) AS key
			WHERE locktype = 'advisory' AND granted AND objsubid = 1
				AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
				AND classid::bigint = (key >> 32) & 4294967295
				AND objid::bigint = key & 4294967295)",
	)
	.fetch_one(db)
	.await?)
}

/// The blocks of the system table, and the bytes of one.
pub(crate) async fn heap_blocks(db: &mut Connection) -> Result<(u64, u64)> {
	let (blocks, size): (i64, i64) = sqlx::query_as(
		"SELECT pg_relation_size('galaxy.system') / current_setting('block_size')::int8,
			current_setting('block_size')::int8",
	)
	.fetch_one(db)
	.await?;
	Ok((u64::try_from(blocks)?, u64::try_from(size)?))
}

/// The columns of `explorer_scan.sql` and `explorer_scan_unscanned.sql`.
pub(crate) struct ScannedSystem {
	pub(crate) address: i64,
	pub(crate) x: Option<f32>,
	pub(crate) y: Option<f32>,
	pub(crate) z: Option<f32>,
	pub(crate) seen: Option<NaiveDate>,
	pub(crate) flags: i16,
}

/// The systems in some blocks of the table, with the flag for those without a scan if
/// `check` says how to find them.
pub(crate) async fn scan(
	db: &mut Connection,
	blocks: Range<u64>,
	check: Option<UnscannedCheck>,
	timeout_seconds: u64,
) -> Result<Vec<ScannedSystem>> {
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SELECT set_config('statement_timeout', $1, true)")
		.bind(format!("{timeout_seconds}s"))
		.execute(&mut *tx)
		.await?;
	let (start, end) = (
		format!("({},0)", blocks.start),
		format!("({},0)", blocks.end),
	);
	let query = match check {
		None => sqlx::query(include_str!("explorer_scan.sql"))
			.bind(start)
			.bind(end),
		Some(check) => sqlx::query(include_str!("explorer_scan_unscanned.sql"))
			.bind(start)
			.bind(end)
			.bind(check == UnscannedCheck::Bodies),
	};
	let rows = query
		.try_map(|row: sqlx::postgres::PgRow| {
			Ok(ScannedSystem {
				address: row.try_get(0)?,
				x: row.try_get(1)?,
				y: row.try_get(2)?,
				z: row.try_get(3)?,
				seen: row.try_get(4)?,
				flags: row.try_get(5)?,
			})
		})
		.fetch_all(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(rows)
}

/// The current date in UTC.
pub(crate) async fn today(db: &mut Connection) -> Result<NaiveDate> {
	Ok(
		sqlx::query_scalar("SELECT (transaction_timestamp() AT TIME ZONE 'UTC')::date")
			.fetch_one(db)
			.await?,
	)
}

/// What the tiles of all generations take on disk.
pub(crate) async fn bytes(db: &mut Connection) -> Result<i64> {
	Ok(
		sqlx::query_scalar("SELECT pg_total_relation_size('edda_galaxy.explorer_tile')")
			.fetch_one(db)
			.await?,
	)
}

/// What identifies a generation.
pub(crate) struct Generation {
	pub(crate) number: i64,
	pub(crate) format: i16,
	/// In UTC, as RFC 3339.
	pub(crate) started_at: String,
	/// The day it started.
	pub(crate) midnight: NaiveDate,
}

/// Starts the next generation. `binding` says how its tiles are made, until its
/// manifest replaces it.
pub(crate) async fn create(
	db: &mut Connection,
	format: i16,
	binding: &Value,
) -> Result<Generation> {
	let (number, started_at, midnight) = sqlx::query_as(
		"INSERT INTO edda_galaxy.explorer_generation (generation, started_at, format, status, manifest)
		SELECT coalesce(max(generation), 0) + 1, transaction_timestamp(), $1, 'building', $2
		FROM edda_galaxy.explorer_generation
		RETURNING generation,
			to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'),
			(started_at AT TIME ZONE 'UTC')::date",
	)
	.bind(format)
	.bind(binding)
	.fetch_one(db)
	.await?;
	Ok(Generation {
		number,
		format,
		started_at,
		midnight,
	})
}

/// How far the build of a generation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub(crate) enum Status {
	Building,
	Ready,
}

pub(crate) struct Found {
	pub(crate) status: Status,
	pub(crate) manifest: Value,
	pub(crate) completed_at: Option<String>,
}

/// The state of a generation, if it is the newest one.
pub(crate) async fn newest(db: &mut Connection, wanted: &Generation) -> Result<Option<Found>> {
	let found: Option<(Status, Value, Option<String>)> = sqlx::query_as(
		"SELECT status, manifest, to_char(completed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')
		FROM edda_galaxy.explorer_generation WHERE generation = $1 AND format = $2
		AND started_at = $3::text::timestamptz AND (started_at AT TIME ZONE 'UTC')::date = $4
		AND generation = (SELECT max(generation) FROM edda_galaxy.explorer_generation)",
	)
	.bind(wanted.number)
	.bind(wanted.format)
	.bind(&wanted.started_at)
	.bind(wanted.midnight)
	.fetch_optional(db)
	.await?;
	Ok(found.map(|(status, manifest, completed_at)| Found {
		status,
		manifest,
		completed_at,
	}))
}

/// Generations that are still being built, or whose build was given up.
pub(crate) async fn unfinished(db: &mut Connection) -> Result<Vec<i64>> {
	Ok(sqlx::query_scalar(
		"SELECT generation FROM edda_galaxy.explorer_generation \
		WHERE status = 'building' ORDER BY generation",
	)
	.fetch_all(db)
	.await?)
}

#[derive(sqlx::FromRow)]
pub(crate) struct Listed {
	pub(crate) generation: i64,
	pub(crate) format: i16,
	pub(crate) status: Status,
	pub(crate) started_at: String,
	pub(crate) completed_at: Option<String>,
	pub(crate) tiles: i64,
	pub(crate) manifest: Value,
}

/// A generation without a count of its tiles, which would take long.
#[derive(Clone, Copy, sqlx::FromRow)]
pub(crate) struct Brief {
	pub(crate) generation: i64,
	pub(crate) format: i16,
	pub(crate) is_ready: bool,
	pub(crate) is_withdrawn: bool,
}

impl Listed {
	pub(crate) fn brief(&self) -> Brief {
		Brief {
			generation: self.generation,
			format: self.format,
			is_ready: self.status == Status::Ready,
			is_withdrawn: self.manifest["withdrawn"] == true,
		}
	}
}

/// Every generation, oldest first.
pub(crate) async fn brief(db: &mut Connection) -> Result<Vec<Brief>> {
	Ok(sqlx::query_as(
		"SELECT generation, format, status = 'ready' AS is_ready,
			manifest @> '{\"withdrawn\":true}' AS is_withdrawn
		FROM edda_galaxy.explorer_generation ORDER BY generation",
	)
	.fetch_all(db)
	.await?)
}

/// The format of the generation that the newest readers see.
pub(crate) async fn active_format(db: &mut Connection) -> Result<Option<i16>> {
	Ok(sqlx::query_scalar(
		"SELECT format FROM edda_galaxy.explorer_generation
		WHERE status = 'ready' AND NOT (manifest @> '{\"withdrawn\":true}')
		ORDER BY generation DESC LIMIT 1",
	)
	.fetch_optional(db)
	.await?)
}

/// Every generation, oldest first.
pub(crate) async fn list(db: &mut Connection) -> Result<Vec<Listed>> {
	Ok(sqlx::query_as(
		"SELECT g.generation, g.format, g.status,
			to_char(g.started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS started_at,
			to_char(g.completed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS completed_at,
			(SELECT count(*) FROM edda_galaxy.explorer_tile t WHERE t.generation = g.generation) AS tiles,
			g.manifest
		FROM edda_galaxy.explorer_generation g ORDER BY g.generation",
	)
	.fetch_all(db)
	.await?)
}

/// The generations that readers see, newest first, without a count of their tiles.
pub(crate) async fn visible(db: &mut Connection) -> Result<Vec<(i64, i16, DateTime<Utc>, Value)>> {
	Ok(sqlx::query_as(
		"SELECT generation, format, started_at, manifest FROM edda_galaxy.explorer_generation
		WHERE status = 'ready' AND NOT (manifest @> '{\"withdrawn\":true}')
		ORDER BY generation DESC LIMIT 2",
	)
	.fetch_all(db)
	.await?)
}

/// Adds tiles, or replaces those that an interrupted build left.
pub(crate) async fn save(db: &mut Connection, generation: i64, tiles: &[Encoded]) -> Result<()> {
	let mut systems = Vec::with_capacity(tiles.len());
	let mut xs = Vec::with_capacity(tiles.len());
	let mut zs = Vec::with_capacity(tiles.len());
	let mut levels = Vec::with_capacity(tiles.len());
	let mut kinds = Vec::with_capacity(tiles.len());
	let mut payloads = Vec::with_capacity(tiles.len());
	for tile in tiles {
		systems.push(i64::try_from(tile.systems)?);
		xs.push(i32::try_from(tile.id.x)?);
		zs.push(i32::try_from(tile.id.z)?);
		levels.push(i16::from(tile.id.level));
		kinds.push(tile.kind.code());
		payloads.push(tile.payload.as_slice());
	}
	let mut tx = db.begin().await?;
	sqlx::query(
		"INSERT INTO edda_galaxy.explorer_tile (generation, systems, x, z, level, kind, payload)
		SELECT $1, * FROM unnest($2::int8[], $3::int4[], $4::int4[], $5::int2[], $6::int2[], $7::bytea[])
		ON CONFLICT (generation, level, x, z) DO UPDATE
			SET systems = EXCLUDED.systems, kind = EXCLUDED.kind, payload = EXCLUDED.payload",
	)
	.bind(generation)
	.bind(&systems)
	.bind(&xs)
	.bind(&zs)
	.bind(&levels)
	.bind(&kinds)
	.bind(&payloads)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}

pub(crate) struct StoredTile<'a> {
	pub(crate) id: TileId,
	pub(crate) systems: u64,
	pub(crate) kind: i16,
	pub(crate) payload: &'a [u8],
}

/// Reads the tiles of a generation one by one, by level and place, until `read` breaks.
pub(crate) async fn each(
	db: &mut Connection,
	generation: i64,
	mut read: impl FnMut(StoredTile<'_>) -> Result<ControlFlow<()>>,
) -> Result<()> {
	let mut stream = sqlx::query(
		"SELECT level,x,z,systems,kind,CASE WHEN octet_length(payload) <= $2 THEN payload END AS payload
		FROM edda_galaxy.explorer_tile WHERE generation=$1 ORDER BY level,x,z",
	)
	.bind(generation)
	.bind(i32::try_from(MAX_PAYLOAD_BYTES)?)
	.fetch(db);
	while let Some(row) = stream.try_next().await? {
		let tile = StoredTile {
			id: TileId {
				level: u8::try_from(row.try_get::<i16, _>("level")?)?,
				x: u32::try_from(row.try_get::<i32, _>("x")?)?,
				z: u32::try_from(row.try_get::<i32, _>("z")?)?,
			},
			systems: u64::try_from(row.try_get::<i64, _>("systems")?)?,
			kind: row.try_get("kind")?,
			payload: row
				.try_get::<Option<&[u8]>, _>("payload")?
				.context("oversized tile payload")?,
		};
		if read(tile)?.is_break() {
			break;
		}
	}
	Ok(())
}

/// Lets readers see a generation and its coverage snapshot, which change together.
/// Returns when.
pub(crate) async fn publish(
	db: &mut Connection,
	generation: &Generation,
	binding: &Value,
	manifest: &Value,
	snapshot: &Value,
) -> Result<String> {
	let mut tx = db.begin().await?;
	let completed: String = sqlx::query_scalar(
		"UPDATE edda_galaxy.explorer_generation SET status='ready', completed_at=clock_timestamp(), manifest=$2
		WHERE generation=$1 AND status='building' AND format=$3 AND manifest=$4 AND started_at=$5::text::timestamptz
		RETURNING to_char(completed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')",
	)
	.bind(generation.number)
	.bind(manifest)
	.bind(generation.format)
	.bind(binding)
	.bind(&generation.started_at)
	.fetch_optional(&mut *tx)
	.await?
	.context("candidate changed before publication")?;
	coverage::save(&mut tx, &generation.started_at, snapshot).await?;
	// Snapshot selection uses observed_at, while manifests use generation.
	// Refuse clock skew or an unpaired predecessor that would break rollback.
	let pair = active_snapshots(&mut tx).await?;
	ensure!(
		pair.first()
			.is_some_and(|&(id, _, _, paired)| id == generation.number && paired)
			&& (generation.format == FORMAT || pair.iter().all(|row| row.3)),
		"active manifest and coverage snapshot order disagree"
	);
	tx.commit().await?;
	Ok(completed)
}

/// Generations before `newest` that nobody needs. This keeps two active generations of
/// each format and the most recently withdrawn generation for clients still using its
/// immutable URLs.
pub(crate) async fn obsolete(db: &mut Connection, newest: i64) -> Result<Vec<i64>> {
	Ok(sqlx::query_scalar(
		"WITH ranked AS (
			SELECT generation, manifest @> '{\"withdrawn\":true}' AS withdrawn,
				row_number() OVER (PARTITION BY format, (manifest @> '{\"withdrawn\":true}') ORDER BY generation DESC) AS n
			FROM edda_galaxy.explorer_generation WHERE status='ready' AND format IN (1,2,3)
		) SELECT generation FROM ranked WHERE generation < $1 AND n > CASE WHEN withdrawn THEN 1 ELSE 2 END",
	)
	.bind(newest)
	.fetch_all(db)
	.await?)
}

/// Deletes some tiles of a generation. Returns how many, which is 0 once none is left.
pub(crate) async fn delete_some(db: &mut Connection, generation: i64) -> Result<u64> {
	Ok(sqlx::query(
		"DELETE FROM edda_galaxy.explorer_tile WHERE (generation, level, x, z) IN (
			SELECT generation, level, x, z FROM edda_galaxy.explorer_tile
			WHERE generation = $1 LIMIT $2)",
	)
	.bind(generation)
	.bind(DELETE_BATCH_TILES)
	.execute(db)
	.await?
	.rows_affected())
}

/// Deletes a generation that has no tiles left.
pub(crate) async fn delete_generation(db: &mut Connection, generation: i64) -> Result<()> {
	sqlx::query("DELETE FROM edda_galaxy.explorer_generation WHERE generation = $1")
		.bind(generation)
		.execute(db)
		.await?;
	Ok(())
}

/// Hides a ready generation from new readers. Pages that loaded it keep finding its tiles.
/// Returns whether there is such a generation.
pub(crate) async fn withdraw(db: &mut Connection, generation: i64) -> Result<bool> {
	let withdrawn = sqlx::query(
		"UPDATE edda_galaxy.explorer_generation SET manifest=manifest || '{\"withdrawn\":true}'::jsonb
		WHERE generation=$1 AND status='ready'",
	)
	.bind(generation)
	.execute(db)
	.await?;
	Ok(withdrawn.rows_affected() == 1)
}

/// The two newest generations that readers see: generation, format, matching snapshot
/// id and whether the selections agree.
/// Call under both the builder lock and the store snapshot lock.
async fn active_snapshots(db: &mut Connection) -> Result<Vec<(i64, i16, i64, bool)>> {
	Ok(sqlx::query_as(
		"WITH active AS (
			SELECT generation,format,started_at,manifest,row_number() OVER (ORDER BY generation DESC) AS n
			FROM edda_galaxy.explorer_generation WHERE status='ready' AND NOT (manifest @> '{\"withdrawn\":true}')
			ORDER BY generation DESC LIMIT 2
		), snapshots AS (
			SELECT id,observed_at,data,complete,row_number() OVER (ORDER BY observed_at DESC,id DESC) AS n
			FROM edda_galaxy.coverage_snapshot WHERE kind='store' ORDER BY observed_at DESC,id DESC LIMIT 2
		)
		SELECT generation,format,coalesce(id,0),coalesce(complete AND observed_at=started_at
			AND data->>'systems'=manifest->>'systems' AND data->'age_edges'=manifest->'age_edges',false)
		FROM active LEFT JOIN snapshots USING(n)
		WHERE NOT EXISTS (SELECT FROM edda_galaxy.explorer_generation WHERE status='building')
		ORDER BY n"
	)
	.fetch_all(db)
	.await?)
}

/// The two generations that [`rollback`] takes, if it would go ahead.
fn rollback_pair(active: &[(i64, i16, i64, bool)]) -> Option<(i64, i64, i64)> {
	match active {
		&[
			(current, FORMAT | v2::FORMAT | v3::FORMAT, snapshot, true),
			(previous, FORMAT | v2::FORMAT | v3::FORMAT, _, true),
		] => Some((current, previous, snapshot)),
		_ => None,
	}
}

/// The generation that can be withdrawn now, and the one that readers see after that.
pub(crate) async fn can_roll_back(db: &mut Connection) -> Result<Option<(i64, i64)>> {
	let pair = rollback_pair(&active_snapshots(db).await?);
	Ok(pair.map(|(from, to, _)| (from, to)))
}

/// One step only. Refuse stale requests, unpaired snapshots and unfinished builds.
/// Never renumber a generation or mutate a tile, including the withdrawn tiles.
pub(crate) async fn rollback(db: &mut Connection, from: i64, to: i64) -> Result<()> {
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL statement_timeout = '5s'")
		.execute(&mut *tx)
		.await?;
	let locked: bool = sqlx::query_scalar(
		"SELECT pg_try_advisory_xact_lock(hashtextextended('edda_galaxy.explorer_tiles', \
		0))",
	)
	.fetch_one(&mut *tx)
	.await?;
	ensure!(
		locked,
		Stop::OtherBuild("another explorer tile build holds the database lock")
	);
	coverage::lock(&mut tx).await?;
	let pair = active_snapshots(&mut tx).await?;
	let Some((current, previous, id)) = rollback_pair(&pair) else {
		bail!(
			"rollback requires two active generations with matching snapshots and no unfinished build"
		);
	};
	ensure!(
		(current, previous) == (from, to),
		"rollback generation pair changed"
	);
	let deleted =
		sqlx::query("DELETE FROM edda_galaxy.coverage_snapshot WHERE id=$1 AND kind='store'")
			.bind(id)
			.execute(&mut *tx)
			.await?;
	ensure!(
		withdraw(&mut tx, from).await? && deleted.rows_affected() == 1,
		"rollback pair changed"
	);
	tx.commit().await?;
	Ok(())
}
