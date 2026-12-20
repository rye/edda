//! Validate the stored candidate while the builder holds its session lock.
//! Keep the visibility change and snapshot switch in one short transaction.
use super::{
	BTreeMap, Builder, Connection, Context, Digest, Encoded, FORMAT, Ordering, PgConnection, Phase,
	Result, Row, Sha256, State, TileCounts, TileId, bail, check_space, ensure, explorer,
	explorer_coverage, json, v2,
};
use explorer::{Decoded, Kind, decompress};
use futures_util::TryStreamExt;

/// Hash the exact output in primary-key order per partition and for levels 0–5.
/// The payload includes the key, kind and count, verified again on readback.
pub(super) fn fingerprint(tiles: &mut [Encoded]) -> [u8; 32] {
	tiles.sort_unstable_by_key(|t| t.id);
	let mut digest = Sha256::new();
	for tile in tiles {
		digest.update(&tile.payload);
	}
	digest.finalize().into()
}

fn validate<C>(tile: &Decoded<C>, id: TileId, systems: u64, kind: i16) -> Result<()> {
	let expected = match tile {
		Decoded::Leaf { .. } => Kind::Leaf,
		Decoded::Aggregate { .. } => Kind::Aggregate,
	};
	ensure!(
		tile.id() == id && tile.systems() == systems && expected.code() == kind,
		"stored tile header mismatch at {id:?}"
	);
	Ok(())
}

impl Builder<'_> {
	async fn verify_tiles(&mut self, state: &State) -> Result<()> {
		ensure!(
			state.next_block == state.end_block
				&& state.rows
					== state.systems()
						+ state.duplicates
						+ state.without_coordinates
						+ state.outside
						+ state.invalid_keys,
			"scan totals do not match the candidate"
		);
		let mut hashes = BTreeMap::<Option<u16>, Sha256>::new();
		let mut counts = TileCounts::default();
		let (mut root, mut leaves, mut bytes) = (None, 0u64, 0u64);
		let mut stream = sqlx::query(
			"SELECT level,x,z,systems,kind,CASE WHEN octet_length(payload) <= $2 THEN payload END AS payload
			FROM edda_galaxy.explorer_tile WHERE generation=$1 ORDER BY level,x,z"
		)
		.bind(state.generation)
		.bind(i32::try_from(explorer::MAX_PAYLOAD_BYTES)?)
		.fetch(&mut self.db);
		while let Some(row) = stream.try_next().await? {
			if self.stop.load(Ordering::Relaxed) {
				return Ok(());
			}
			let id = TileId {
				level: u8::try_from(row.try_get::<i16, _>("level")?)?,
				x: u32::try_from(row.try_get::<i32, _>("x")?)?,
				z: u32::try_from(row.try_get::<i32, _>("z")?)?,
			};
			let systems = u64::try_from(row.try_get::<i64, _>("systems")?)?;
			let kind = row.try_get::<i16, _>("kind")?;
			let payload = row
				.try_get::<Option<&[u8]>, _>("payload")?
				.context("oversized tile payload")?;
			let raw = decompress(payload)?;
			if state.codec.format == FORMAT {
				validate(&explorer::decode(&raw)?, id, systems, kind)?;
			} else {
				validate(&v2::decode(&raw)?, id, systems, kind)?;
			}
			hashes.entry(id.partition()).or_default().update(payload);
			bytes += payload.len() as u64;
			if id == TileId::ROOT {
				root = Some(systems);
			}
			if kind == Kind::Leaf.code() {
				counts.leaf += 1;
				leaves = leaves.checked_add(systems).context("leaf count overflow")?;
			} else {
				counts.aggregate += 1;
			}
		}
		ensure!(
			root == Some(state.systems())
				&& leaves == state.systems()
				&& bytes == state.payload_bytes()
				&& counts == state.tiles(),
			"candidate totals mismatch"
		);
		let mut check = |key, expected: [u8; 32]| -> Result<()> {
			let digest = hashes.remove(&key).context("missing tile group")?;
			ensure!(
				<[u8; 32]>::from(digest.finalize()) == expected,
				"stored payloads differ from build"
			);
			Ok(())
		};
		check(None, state.top_digest)?;
		for (&partition, p) in &state.partitions {
			if p.written {
				check(Some(partition), p.tile_digest)?;
			}
		}
		ensure!(hashes.is_empty(), "unexpected tile group");
		Ok(())
	}

	pub(super) async fn publish(&mut self, state: &mut State) -> Result<()> {
		ensure!(
			state.codec.format == FORMAT
				|| (self.options.confirm_compatible_reader
					&& self.options.publish_generation == Some(state.generation)),
			"compatible reader confirmation required"
		);
		self.verify_tiles(state).await?;
		if self.stopped() {
			return Ok(());
		}
		let manifest = state.codec.manifest(state.manifest()?, state.midnight)?;
		let coverage = self.coverage(state).await?;
		ensure!(
			coverage["systems"] == state.systems()
				&& coverage["age_edges"] == manifest["age_edges"],
			"coverage does not match manifest"
		);
		if self.stopped() {
			return Ok(());
		}
		if let Some(volume) = self.volume {
			check_space(volume, self.reserve)?;
		}
		let mut tx = self.db.begin().await?;
		let completed: String = sqlx::query_scalar(
			"UPDATE edda_galaxy.explorer_generation SET status='ready', completed_at=clock_timestamp(), manifest=$2
			WHERE generation=$1 AND status='building' AND format=$3 AND manifest=$4 AND started_at=$5::text::timestamptz
			RETURNING to_char(completed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')"
		)
		.bind(state.generation)
		.bind(&manifest)
		.bind(state.codec.format)
		.bind(state.codec.binding(state.leaf_cap))
		.bind(&state.started_at)
		.fetch_optional(&mut *tx)
		.await?
		.context("candidate changed before publication")?;
		explorer_coverage::store(&mut tx, &state.started_at, &coverage).await?;
		// Snapshot selection uses observed_at, while manifests use generation.
		// Refuse clock skew or an unpaired predecessor that would break rollback.
		let pair = active_snapshots(&mut tx).await?;
		ensure!(
			pair.first()
				.is_some_and(|&(id, _, _, paired)| id == state.generation && paired)
				&& (state.codec.format == FORMAT || pair.iter().all(|row| row.3)),
			"active manifest and coverage snapshot order disagree"
		);
		tx.commit().await?;
		eprintln!(
			"{}",
			json!({"event":"explorer_generation_published","generation":state.generation.to_string()})
		);
		state.completed_at = Some(completed);
		state.phase = Phase::Prune;
		self.save(state)
	}

	pub(super) async fn prune(&mut self, state: &mut State) -> Result<()> {
		// Keep two active generations of each format and the most recently
		// withdrawn generation for clients still using its immutable URLs.
		let obsolete: Vec<i64> = sqlx::query_scalar(
			"WITH ranked AS (
				SELECT generation, manifest @> '{\"withdrawn\":true}' AS withdrawn,
					row_number() OVER (PARTITION BY format, (manifest @> '{\"withdrawn\":true}') ORDER BY generation DESC) AS n
				FROM edda_galaxy.explorer_generation WHERE status='ready' AND format IN (1,2)
			) SELECT generation FROM ranked WHERE generation < $1 AND n > CASE WHEN withdrawn THEN 1 ELSE 2 END"
		)
		.bind(state.generation)
		.fetch_all(&mut self.db)
		.await?;
		for generation in obsolete {
			if !self.delete_generation(generation).await? {
				return Ok(());
			}
		}
		self.clear_scratch()?;
		state.phase = Phase::Done;
		self.save(state)
	}
}

/// Generation, format, matching snapshot id and whether the selections agree.
/// Call under both the builder lock and the store snapshot lock.
async fn active_snapshots(db: &mut PgConnection) -> Result<Vec<(i64, i16, i64, bool)>> {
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

/// One step only. Refuse stale requests, unpaired snapshots and unfinished builds.
/// Never renumber a generation or mutate a tile, including the withdrawn tiles.
pub(super) async fn rollback(db: &mut PgConnection, from: i64, to: i64) -> Result<()> {
	let mut tx = db.begin().await?;
	sqlx::query("SET LOCAL statement_timeout = '5s'")
		.execute(&mut *tx)
		.await?;
	let locked: bool = sqlx::query_scalar(
		"SELECT pg_try_advisory_xact_lock(hashtextextended('edda_galaxy.explorer_tiles', 0))",
	)
	.fetch_one(&mut *tx)
	.await?;
	ensure!(
		locked,
		"another explorer tile build holds the database lock"
	);
	sqlx::query("SELECT pg_advisory_xact_lock(3671360042)")
		.execute(&mut *tx)
		.await?;
	let pair = active_snapshots(&mut tx).await?;
	let [
		(current, v2::FORMAT, id, true),
		(previous, FORMAT | v2::FORMAT, _, true),
	] = pair.as_slice()
	else {
		bail!(
			"rollback requires two active generations with matching snapshots and no unfinished build"
		);
	};
	ensure!(
		(*current, *previous) == (from, to),
		"rollback generation pair changed"
	);
	let deleted =
		sqlx::query("DELETE FROM edda_galaxy.coverage_snapshot WHERE id=$1 AND kind='store'")
			.bind(id)
			.execute(&mut *tx)
			.await?;
	let withdrawn = sqlx::query(
		"UPDATE edda_galaxy.explorer_generation SET manifest=manifest || '{\"withdrawn\":true}'::jsonb
		WHERE generation=$1 AND status='ready'",
	)
	.bind(from)
	.execute(&mut *tx)
	.await?;
	ensure!(
		deleted.rows_affected() == 1 && withdrawn.rows_affected() == 1,
		"rollback pair changed"
	);
	tx.commit().await?;
	Ok(())
}
