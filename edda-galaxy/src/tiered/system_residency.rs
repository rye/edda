//! Single-system replacement inside the existing spatial lock hierarchy.
#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "parent storage imports are shared with the fixtures"
	)
)]
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Residency {
	None,
	ChunkPacked,
	SystemPacked,
	Unpacked,
}

#[derive(Debug, serde::Serialize)]
pub struct ResidencyStatus {
	pub key: SystemKey,
	pub directory_present: bool,
	pub cell: Option<Cell>,
	pub residency: Residency,
	pub region: Option<u8>,
}

#[derive(Debug, serde::Serialize)]
pub struct ResidencyReport {
	pub key: SystemKey,
	pub region: Option<u8>,
	pub from: Residency,
	pub to: Residency,
	pub body_count: usize,
	pub station_count: usize,
	/// Encoded size of the single-system envelope, including codec overhead.
	pub encoded_bytes: usize,
	/// True when the replacement was committed. False for a dry run or no-op.
	pub committed: bool,
	pub equivalent: bool,
}

fn region_bucket(region: Option<u8>) -> i16 {
	i16::from(region.unwrap_or(0))
}

pub(super) async fn chunk_state(db: &mut PgConnection, w: World, cell: Cell) -> Result<String> {
	Ok(
		sqlx::query_scalar("SELECT state FROM edda_galaxy_v1.chunk WHERE world=$1 AND cell=$2")
			.bind(world(w))
			.bind(cell.compact().to_vec())
			.fetch_one(db)
			.await?,
	)
}

pub(super) fn encode_single(tree: &DetailTree) -> Result<(Value, usize)> {
	let mut envelope = PackedDetails {
		contract: VERSION.into(),
		systems: vec![tree.clone()],
	};
	envelope.normalize();
	envelope.validate(tree.key.world, &[tree.key].into())?;
	let payload = codec::packed(&envelope)?;
	let bytes = encoded_bytes(&payload, MAX_CHUNK_BYTES)?;
	Ok((payload, bytes))
}

pub(super) fn decode_single(payload: Value, k: SystemKey) -> Result<DetailTree> {
	let mut envelope = codec::decode_packed(payload)?;
	envelope.normalize();
	envelope.validate(k.world, &[k].into())?;
	envelope.systems.pop().context("empty system envelope")
}

pub(super) async fn member_tree(db: &mut PgConnection, k: SystemKey) -> Result<DetailTree> {
	let payload: Option<Value> = sqlx::query_scalar(
		"SELECT payload FROM edda_galaxy_v1.system_packed WHERE world=$1 AND address=$2",
	)
	.bind(world(k.world))
	.bind(k.address.to_string())
	.fetch_optional(&mut *db)
	.await?;
	if let Some(payload) = payload {
		return decode_single(payload, k);
	}
	let mut tree = unpacked(db, k).await?;
	tree.bodies.sort_by(|a, b| a.identity.cmp(&b.identity));
	tree.stations.sort_by_key(|s| s.market_id);
	Ok(tree)
}

pub(super) async fn put_envelope(
	db: &mut PgConnection,
	k: SystemKey,
	region: Option<u8>,
	payload: Value,
	bytes: usize,
) -> Result<()> {
	sqlx::query("INSERT INTO edda_galaxy_v1.system_packed(world,address,region,payload,canonical_bytes) VALUES($1,$2,$3,$4,$5)
		ON CONFLICT(world,address) DO UPDATE SET region=excluded.region,payload=excluded.payload,canonical_bytes=excluded.canonical_bytes")
		.bind(world(k.world))
		.bind(k.address.to_string())
		.bind(region_bucket(region))
		.bind(payload)
		.bind(i32::try_from(bytes)?)
		.execute(db)
		.await?;
	Ok(())
}

pub(super) async fn put_system_packed(
	db: &mut PgConnection,
	tree: &DetailTree,
	region: Option<u8>,
) -> Result<()> {
	let (payload, bytes) = encode_single(tree)?;
	put_envelope(db, tree.key, region, payload, bytes).await
}

pub(super) async fn remove_system_packed(db: &mut PgConnection, k: SystemKey) -> Result<()> {
	sqlx::query("DELETE FROM edda_galaxy_v1.system_packed WHERE world=$1 AND address=$2")
		.bind(world(k.world))
		.bind(k.address.to_string())
		.execute(db)
		.await?;
	Ok(())
}

async fn status(db: &mut PgConnection, k: SystemKey) -> Result<ResidencyStatus> {
	let position: Option<(f64, f64, f64)> = sqlx::query_as(
		"SELECT x,y,z FROM edda_galaxy_v1.system_index WHERE world=$1 AND address=$2",
	)
	.bind(world(k.world))
	.bind(k.address.to_string())
	.fetch_optional(&mut *db)
	.await?;
	let cell = membership(db, k).await?;
	let residency = if let Some(cell) = cell {
		let (state, packed, unpacked): (String, bool, bool) = sqlx::query_as(
			"SELECT c.state,p.address IS NOT NULL,d.address IS NOT NULL
			FROM edda_galaxy_v1.membership m
			JOIN edda_galaxy_v1.chunk c ON c.world=m.world AND c.cell=m.cell
			LEFT JOIN edda_galaxy_v1.system_packed p ON p.world=m.world AND p.address=m.address
			LEFT JOIN edda_galaxy_v1.system_detail d ON d.world=m.world AND d.address=m.address
			WHERE m.world=$1 AND m.address=$2 AND m.cell=$3",
		)
		.bind(world(k.world))
		.bind(k.address.to_string())
		.bind(cell.compact().to_vec())
		.fetch_one(db)
		.await?;
		match (state.as_str(), packed, unpacked) {
			("packed", false, false) => Residency::ChunkPacked,
			("unpacked", true, false) => Residency::SystemPacked,
			("unpacked", false, true) => Residency::Unpacked,
			_ => anyhow::bail!("expected one authoritative system detail representation"),
		}
	} else {
		Residency::None
	};
	Ok(ResidencyStatus {
		key: k,
		directory_present: position.is_some(),
		cell,
		residency,
		region: position.and_then(|(x, y, z)| region(PositionLy { x, y, z })),
	})
}

/// Report baseline directory and residency under one snapshot, without reading
/// packed payloads or the independent live overlay.
///
/// # Errors
/// Returns an error if the snapshot or stored residency cannot be read.
pub async fn system_residency(db: &mut PgConnection, k: SystemKey) -> Result<ResidencyStatus> {
	edda_pg_session::ensure_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *tx)
		.await?;
	let result = status(&mut tx, k).await?;
	tx.commit().await?;
	Ok(result)
}

/// Change one system in a leaf with independent member authorities. A system
/// in a legacy shared envelope needs an explicit chunk-level conversion first.
///
/// # Errors
/// Returns an error if the replacement cannot be validated or published.
pub async fn set_system_packed(
	db: &mut PgConnection,
	k: SystemKey,
	packed: bool,
	dry_run: bool,
) -> Result<ResidencyReport> {
	for _ in 0..3 {
		let mut write = Write::begin(db).await?;
		sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
			.execute(&mut *write.tx)
			.await?;
		let initial = membership(&mut write.tx, k)
			.await?
			.context("system has no retained details")?;
		let root = root_cell(initial)?;
		write.root(k.world, root).await?;
		let cell = membership(&mut write.tx, k)
			.await?
			.context("system has no retained details")?;
		if root_cell(cell)? != root {
			// A coordinate correction won before we acquired exclusion. Release
			// the old root before trying to acquire a different root.
			write.tx.rollback().await?;
			continue;
		}
		write.lock_chunks(k.world, [cell]).await?;
		sqlx::query(
			"SELECT address FROM edda_galaxy_v1.membership WHERE world=$1 AND address=$2 FOR UPDATE",
		)
		.bind(world(k.world))
		.bind(k.address.to_string())
		.fetch_one(&mut *write.tx)
		.await?;

		let current = status(&mut write.tx, k).await?;
		ensure!(current.directory_present, "member without directory");
		ensure!(
			current.residency != Residency::ChunkPacked,
			"system belongs to a shared chunk envelope; use chunk-level unpack first"
		);
		let to = if packed {
			Residency::SystemPacked
		} else {
			Residency::Unpacked
		};
		let before = SystemDetails::from_parts(
			metadata(&mut write.tx, k).await?,
			member_tree(&mut write.tx, k).await?,
		)?;
		codec::system_bytes(&before)?;
		let (metadata_before, tree) = before.into_parts();
		let (payload, bytes) = encode_single(&tree)?;
		let changed = current.residency != to;
		if changed {
			if packed {
				put_envelope(&mut write.tx, k, current.region, payload, bytes).await?;
				remove_unpacked(&mut write.tx, k).await?;
			} else {
				put_unpacked(&mut write.tx, &tree).await?;
				remove_system_packed(&mut write.tx, k).await?;
			}
			let after = details(&mut write.tx, k)
				.await?
				.context("replacement missing")?;
			ensure!(
				after == SystemDetails::from_parts(metadata_before, tree.clone())?,
				"system residency replacement changed details"
			);
			// The replacement has been checked with the same codec/validator
			// as the reader. The chunk guard checks every authority and the
			// deferred-FK probe also runs before a successful dry-run rollback.
			write.dirty.insert((k.world, cell));
		}

		let committed = changed && !dry_run;
		write.finish(committed).await?;
		return Ok(ResidencyReport {
			key: k,
			region: current.region,
			from: current.residency,
			to,
			body_count: tree.bodies.len(),
			station_count: tree.stations.len(),
			encoded_bytes: bytes,
			committed,
			equivalent: true,
		});
	}
	anyhow::bail!("system membership changed roots repeatedly; retry the operation")
}

#[cfg(test)]
#[path = "system_residency_tests.rs"]
mod tests;
