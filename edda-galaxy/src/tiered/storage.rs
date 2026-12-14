#[cfg_attr(
	not(test),
	expect(
		clippy::wildcard_imports,
		reason = "the parent imports are shared with nested fixture or storage modules"
	)
)]
use super::*;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::de::DeserializeOwned;
#[path = "import_batch.rs"]
mod import_batch;
pub use import_batch::{SourceWrite, SourceWriteReport, ingest_source_batch_tx};
#[path = "system_residency.rs"]
mod system_residency;
pub use system_residency::{
	Residency, ResidencyReport, ResidencyStatus, set_system_packed, system_residency,
};
use system_residency::{member_tree, put_system_packed, remove_system_packed};

pub(super) fn world(world: World) -> &'static str {
	match world {
		World::Live => "live",
		World::Legacy => "legacy",
		World::Unknown => "unknown",
	}
}
pub(super) fn key(world: &str, address: &str) -> Result<SystemKey> {
	Ok(SystemKey {
		world: serde_json::from_value(json!(world))?,
		address: address.parse()?,
	})
}
#[expect(
	clippy::cast_precision_loss,
	reason = "cell bounds are at most 2^51 ticks, exactly representable by f64"
)]
fn bound_ly(ticks: i64) -> f64 {
	ticks as f64 / 1024.
}
fn json_opt<T: serde::Serialize>(value: Option<&T>) -> Result<Option<Value>> {
	value
		.map(serde_json::to_value)
		.transpose()
		.map_err(Into::into)
}
fn from_opt<T: DeserializeOwned>(row: &sqlx::postgres::PgRow, field: &str) -> Result<Option<T>> {
	row.try_get::<Option<Value>, _>(field)?
		.map(serde_json::from_value)
		.transpose()
		.map_err(Into::into)
}

pub(super) async fn directory(
	db: &mut PgConnection,
	k: SystemKey,
) -> Result<Option<(DirectoryEntry, DirectoryEvidence)>> {
	let row = sqlx::query("SELECT s.*,e.base_observed_seconds,e.base_observed_nanos,e.base_original_timestamp,e.exceptions,e.source_coordinates,encode(e.base_record_sha256,'hex') AS record,d.source,d.source_schema,d.transformation,encode(d.artifact_sha256,'hex') AS artifact,d.record_digest_scope FROM edda_galaxy_v1.system_index s JOIN edda_galaxy_v1.directory_evidence e USING(world,address) JOIN edda_galaxy_v1.source_descriptor d ON d.id=e.base_source WHERE s.world=$1 AND s.address=$2")
		.bind(world(k.world)).bind(k.address.to_string()).fetch_optional(db).await?;
	let Some(row) = row else {
		return Ok(None);
	};
	let observed_at = row
		.try_get::<Option<i64>, _>("base_observed_seconds")?
		.map(|seconds| {
			DateTime::<Utc>::from_timestamp(
				seconds,
				u32::try_from(row.get::<i32, _>("base_observed_nanos"))
					.context("invalid stored directory time")?,
			)
			.context("invalid stored directory time")
			.map(|v| v.to_rfc3339_opts(SecondsFormat::Nanos, true))
		})
		.transpose()?;
	let support = Support {
		source: row.try_get("source")?,
		source_schema: row.try_get("source_schema")?,
		transformation: row.try_get("transformation")?,
		artifact_sha256: row.try_get("artifact")?,
		record_sha256: row.try_get("record")?,
		record_digest_scope: serde_json::from_value(json!(
			row.try_get::<String, _>("record_digest_scope")?
		))?,
		source_path: String::new(),
		original_timestamp: row.try_get("base_original_timestamp")?,
	};
	let exceptions: Value = row.try_get("exceptions")?;
	let stamp = |field: &str| -> Result<Fact<()>> {
		if let Some(value) = exceptions.get(field) {
			Ok(serde_json::from_value(value.clone())?)
		} else {
			let mut support = support.clone();
			support.source_path = format!("/{field}");
			Ok(Fact {
				value: (),
				observed_at: observed_at.clone(),
				support: [support].into(),
			})
		}
	};

	// source_coordinates is a JSONB string containing a complete Fact<Value>.
	let source_coordinates = match row.try_get::<Option<Value>, _>("source_coordinates")? {
		None => None,
		Some(v) => Some(serde_json::from_str(
			v.as_str()
				.context("unsupported source-coordinate encoding")?,
		)?),
	};
	let entry = DirectoryEntry {
		key: k,
		name: row.try_get("name")?,
		position_ly: PositionLy {
			x: row.try_get("x")?,
			y: row.try_get("y")?,
			z: row.try_get("z")?,
		},
	};
	let evidence = DirectoryEvidence {
		name: stamp("name")?,
		position: stamp("coords")?,
		source_coordinates,
	};
	entry.validate()?;
	evidence.name.validate()?;
	evidence.position.validate()?;
	Ok(Some((entry, evidence)))
}
async fn positions(
	db: &mut PgConnection,
	w: World,
	keys: impl IntoIterator<Item = SystemKey>,
) -> Result<BTreeMap<String, PositionLy>> {
	let addresses: Vec<_> = keys
		.into_iter()
		.map(|key| key.address.to_string())
		.collect();
	let rows: Vec<(String, f64, f64, f64)> = sqlx::query_as(
		"SELECT address,x,y,z FROM edda_galaxy_v1.system_index WHERE world=$1 AND address=ANY($2)",
	)
	.bind(world(w))
	.bind(&addresses)
	.fetch_all(db)
	.await?;
	ensure!(rows.len() == addresses.len(), "member without directory");
	Ok(rows
		.into_iter()
		.map(|(address, x, y, z)| (address, PositionLy { x, y, z }))
		.collect())
}

/// One physical directory encoder for both reconciled and new-row writes.
struct DirectoryRecord {
	base: Support,
	descriptor_hash: String,
	seconds: Option<i64>,
	nanos: Option<i32>,
	exceptions: Value,
	coordinates: Option<Value>,
}
impl DirectoryRecord {
	fn new(evidence: &DirectoryEvidence) -> Result<Self> {
		let base = evidence
			.name
			.support
			.first()
			.context("directory source missing")?
			.clone();
		let descriptor = json!({"source":base.source,"source_schema":base.source_schema,"transformation":base.transformation,"artifact_sha256":base.artifact_sha256,"record_digest_scope":base.record_digest_scope});
		let descriptor_hash = semantic_hash(&descriptor)?;
		let time = evidence
			.name
			.observed_at
			.as_deref()
			.map(DateTime::parse_from_rfc3339)
			.transpose()?;
		let mut exceptions = Map::new();
		for (field, stamp) in [("name", &evidence.name), ("coords", &evidence.position)] {
			let mut default = evidence.name.clone();
			default.support = [base.clone()].into();
			let mut support = default.support.pop_first().unwrap();
			support.source_path = format!("/{field}");
			default.support.insert(support);
			if &default != stamp {
				exceptions.insert(field.into(), serde_json::to_value(stamp)?);
			}
		}

		Ok(Self {
			base,
			descriptor_hash,
			seconds: time.as_ref().map(chrono::DateTime::timestamp),
			nanos: time
				.as_ref()
				.map(|t| i32::try_from(t.timestamp_subsec_nanos()))
				.transpose()?,
			exceptions: Value::Object(exceptions),
			coordinates: evidence
				.source_coordinates
				.as_ref()
				.map(|v| serde_json::to_string(v).map(Value::String))
				.transpose()?,
		})
	}
}
async fn descriptor(db: &mut PgConnection, record: &DirectoryRecord) -> Result<i32> {
	let base = &record.base;
	let existing: Option<i32> = sqlx::query_scalar(
		"SELECT id FROM edda_galaxy_v1.source_descriptor WHERE descriptor_hash=decode($1,'hex')",
	)
	.bind(&record.descriptor_hash)
	.fetch_optional(&mut *db)
	.await?;
	if let Some(id) = existing {
		return Ok(id);
	}
	Ok(sqlx::query_scalar("INSERT INTO edda_galaxy_v1.source_descriptor(descriptor_hash,source,source_schema,transformation,artifact_sha256,record_digest_scope) VALUES(decode($1,'hex'),$2,$3,$4,decode($5,'hex'),$6) RETURNING id")
		.bind(&record.descriptor_hash).bind(&base.source).bind(&base.source_schema).bind(&base.transformation).bind(&base.artifact_sha256).bind(serde_json::to_value(base.record_digest_scope)?.as_str().unwrap()).fetch_one(db).await?)
}
async fn put_directory(
	db: &mut PgConnection,
	entry: &DirectoryEntry,
	evidence: &DirectoryEvidence,
) -> Result<()> {
	let record = DirectoryRecord::new(evidence)?;
	let descriptor_id = descriptor(db, &record).await?;
	sqlx::query("INSERT INTO edda_galaxy_v1.system_index VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(world,address) DO UPDATE SET name=excluded.name,x=excluded.x,y=excluded.y,z=excluded.z")
		.bind(world(entry.key.world)).bind(entry.key.address.to_string()).bind(&entry.name).bind(entry.position_ly.x).bind(entry.position_ly.y).bind(entry.position_ly.z).execute(&mut *db).await?;
	sqlx::query("INSERT INTO edda_galaxy_v1.directory_evidence VALUES($1,$2,$3,decode($4,'hex'),$5,$6,$7,$8,$9) ON CONFLICT(world,address) DO UPDATE SET base_source=excluded.base_source,base_record_sha256=excluded.base_record_sha256,base_observed_seconds=excluded.base_observed_seconds,base_observed_nanos=excluded.base_observed_nanos,base_original_timestamp=excluded.base_original_timestamp,exceptions=excluded.exceptions,source_coordinates=excluded.source_coordinates")
		.bind(world(entry.key.world)).bind(entry.key.address.to_string()).bind(descriptor_id).bind(&record.base.record_sha256).bind(record.seconds).bind(record.nanos).bind(&record.base.original_timestamp).bind(record.exceptions).bind(record.coordinates).execute(db).await?;
	Ok(())
}
async fn metadata(db: &mut PgConnection, k: SystemKey) -> Result<SystemMetadata> {
	let row =
		sqlx::query("SELECT * FROM edda_galaxy_v1.system_metadata WHERE world=$1 AND address=$2")
			.bind(world(k.world))
			.bind(k.address.to_string())
			.fetch_one(db)
			.await?;
	Ok(SystemMetadata {
		primary_star_class: from_opt(&row, "primary_star_class")?,
		primary_star_class_ambiguous: row.try_get("primary_star_class_ambiguous")?,
		population: from_opt(&row, "population")?,
		allegiance: from_opt(&row, "allegiance")?,
		government: from_opt(&row, "government")?,
		extensions: codec::decode_extensions(row.try_get("extensions")?)?,
	})
}
async fn put_metadata(db: &mut PgConnection, d: &SystemDetails) -> Result<()> {
	codec::system_bytes(d)?;
	sqlx::query("INSERT INTO edda_galaxy_v1.system_metadata VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(world,address) DO UPDATE SET primary_star_class=excluded.primary_star_class,primary_star_class_ambiguous=excluded.primary_star_class_ambiguous,population=excluded.population,allegiance=excluded.allegiance,government=excluded.government,extensions=excluded.extensions")
		.bind(world(d.key.world)).bind(d.key.address.to_string()).bind(json_opt(d.metadata.primary_star_class.as_ref())?).bind(d.metadata.primary_star_class_ambiguous).bind(json_opt(d.metadata.population.as_ref())?).bind(json_opt(d.metadata.allegiance.as_ref())?).bind(json_opt(d.metadata.government.as_ref())?).bind(codec::extensions(&d.metadata.extensions)?).execute(db).await?;
	Ok(())
}
pub(super) async fn membership(db: &mut PgConnection, k: SystemKey) -> Result<Option<Cell>> {
	let id: Option<Vec<u8>> = sqlx::query_scalar(
		"SELECT cell FROM edda_galaxy_v1.membership WHERE world=$1 AND address=$2",
	)
	.bind(world(k.world))
	.bind(k.address.to_string())
	.fetch_optional(db)
	.await?;
	id.map(|v| {
		ensure!(v.len() == 20, "invalid cell bytes");
		let root: Vec<i32> = v[..12]
			.as_chunks::<4>()
			.0
			.iter()
			.map(|v| i32::from_be_bytes(*v))
			.collect();
		let path = u64::from_be_bytes(v[12..].try_into()?);
		Ok(serde_json::from_value(json!({"root":root,"path":path}))?)
	})
	.transpose()
}
pub(super) async fn trees(db: &mut PgConnection, w: World, cell: Cell) -> Result<Vec<DetailTree>> {
	let row =
		sqlx::query("SELECT state,payload FROM edda_galaxy_v1.chunk WHERE world=$1 AND cell=$2")
			.bind(world(w))
			.bind(cell.compact().to_vec())
			.fetch_optional(&mut *db)
			.await?;
	let Some(row) = row else {
		return Ok(vec![]);
	};
	let members: Vec<String> = sqlx::query_scalar("SELECT address FROM edda_galaxy_v1.membership WHERE world=$1 AND cell=$2 ORDER BY address COLLATE \"C\"").bind(world(w)).bind(cell.compact().to_vec()).fetch_all(&mut *db).await?;
	let keys: BTreeSet<SystemKey> = members
		.iter()
		.map(|s| key(world(w), s))
		.collect::<Result<_>>()?;
	let state: String = row.try_get("state")?;
	let mut packed = if state == "packed" {
		codec::decode_packed(row.try_get("payload")?)?
	} else {
		if state == "internal" {
			ensure!(keys.is_empty(), "internal node has members");
			return Ok(vec![]);
		}
		ensure!(state == "unpacked", "unknown chunk state");
		let payloads: Vec<(String, Value)> = sqlx::query_as(
			"SELECT p.address, p.payload FROM edda_galaxy_v1.membership m
			 JOIN edda_galaxy_v1.system_packed p USING (world,address)
			 WHERE m.world=$1 AND m.cell=$2",
		)
		.bind(world(w))
		.bind(cell.compact().to_vec())
		.fetch_all(&mut *db)
		.await?;
		let mut payloads: BTreeMap<_, _> = payloads.into_iter().collect();
		let mut systems = Vec::with_capacity(keys.len());
		for k in &keys {
			systems.push(
				if let Some(payload) = payloads.remove(&k.address.to_string()) {
					system_residency::decode_single(payload, *k)?
				} else {
					unpacked(db, *k).await?
				},
			);
		}
		PackedDetails {
			contract: VERSION.into(),
			systems,
		}
	};
	packed.normalize();
	packed.validate(w, &keys)?;
	Ok(packed.systems)
}
/// Resolve only after root exclusion. Absent children are valid empty leaves;
/// an internal parent is retained forever, including after its last member moves.
async fn leaf(db: &mut PgConnection, w: World, position: PositionLy) -> Result<Cell> {
	leaf_cached(db, w, position, &mut BTreeMap::new()).await
}
/// A batch holds every relevant root lock before using this cache. No other
/// writer can change its traversed topology until the cache is discarded.
async fn leaf_cached(
	db: &mut PgConnection,
	w: World,
	position: PositionLy,
	cache: &mut BTreeMap<(World, Cell), bool>,
) -> Result<Cell> {
	let mut cell = Cell::root_for(position)?;
	loop {
		let internal = if let Some(internal) = cache.get(&(w, cell)) {
			*internal
		} else {
			let state: Option<String> = sqlx::query_scalar(
				"SELECT state FROM edda_galaxy_v1.chunk WHERE world=$1 AND cell=$2",
			)
			.bind(world(w))
			.bind(cell.compact().to_vec())
			.fetch_optional(&mut *db)
			.await?;
			let internal = state.as_deref() == Some("internal");
			cache.insert((w, cell), internal);
			internal
		};
		if !internal {
			return Ok(cell);
		}
		cell = child_for(cell, position)?;
	}
}
fn child_for(cell: Cell, position: PositionLy) -> Result<Cell> {
	ensure!(cell.contains(position)?, "position outside parent bounds");
	let p = ticks(position)?;
	let (low, high) = cell.bounds_ticks();
	let number = (0..3).fold(0, |bits, axis| {
		bits | (u8::from(p[axis] >= low[axis] + (high[axis] - low[axis]) / 2) << axis)
	});
	cell.child(number)
}

async fn unpacked(db: &mut PgConnection, k: SystemKey) -> Result<DetailTree> {
	let counts: (i32, i32) = sqlx::query_as(
		"SELECT body_count,station_count FROM edda_galaxy_v1.system_detail WHERE world=$1 AND address=$2",
	)
	.bind(world(k.world))
	.bind(k.address.to_string())
	.fetch_one(&mut *db)
	.await?;
	let mut bodies = Vec::new();
	for row in sqlx::query("SELECT * FROM edda_galaxy_v1.body_detail WHERE world=$1 AND system_address=$2 ORDER BY identity_kind,identity_id COLLATE \"C\"").bind(world(k.world)).bind(k.address.to_string()).fetch_all(&mut *db).await? {
		bodies.push(BodyDetail {identity:serde_json::from_value(json!({"kind":row.try_get::<String,_>("identity_kind")?,"id":row.try_get::<String,_>("identity_id")?}))?,identity_support:serde_json::from_value(row.try_get("identity_support")?)?,body_address:row.try_get::<Option<String>,_>("body_address")?.map(|s|s.parse()).transpose()?,name:from_opt(&row,"name")?,body_type:from_opt(&row,"body_type")?,sub_type:from_opt(&row,"sub_type")?,main_star:from_opt(&row,"main_star")?,spectral_class:from_opt(&row,"spectral_class")?,landable:from_opt(&row,"landable")?,temperature_k:from_opt(&row,"temperature_k")?,materials_percent:from_opt(&row,"materials_percent")?,parents:from_opt(&row,"parents")?,extensions:codec::decode_extensions(row.try_get("extensions")?)?});
	}
	let mut stations = Vec::new();
	for row in sqlx::query("SELECT * FROM edda_galaxy_v1.station_detail WHERE world=$1 AND system_address=$2 ORDER BY market_id COLLATE \"C\"").bind(world(k.world)).bind(k.address.to_string()).fetch_all(&mut *db).await? {
		stations.push(StationDetail {market_id:row.try_get::<String,_>("market_id")?.parse()?,identity_support:serde_json::from_value(row.try_get("identity_support")?)?,parent_body:from_opt(&row,"parent_stamp")?,name:from_opt(&row,"name")?,station_type:from_opt(&row,"station_type")?,carrier_docking_access:from_opt(&row,"carrier_docking_access")?,services:from_opt(&row,"services")?,extensions:codec::decode_extensions(row.try_get("extensions")?)?});
	}
	ensure!(
		(i32::try_from(bodies.len()), i32::try_from(stations.len()))
			== (Ok(counts.0), Ok(counts.1)),
		"incomplete detail rows"
	);
	Ok(DetailTree {
		key: k,
		bodies,
		stations,
	})
}
async fn put_unpacked(db: &mut PgConnection, tree: &DetailTree) -> Result<()> {
	let w = world(tree.key.world);
	let address = tree.key.address.to_string();
	sqlx::query("INSERT INTO edda_galaxy_v1.system_detail VALUES($1,$2,$3,$4)")
		.bind(w)
		.bind(&address)
		.bind(i32::try_from(tree.bodies.len())?)
		.bind(i32::try_from(tree.stations.len())?)
		.execute(&mut *db)
		.await?;
	for body in &tree.bodies {
		let id = serde_json::to_value(&body.identity)?;
		sqlx::query("INSERT INTO edda_galaxy_v1.body_detail VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)")
			.bind(w).bind(&address).bind(id["kind"].as_str().unwrap()).bind(id["id"].as_str().unwrap()).bind(serde_json::to_value(&body.identity_support)?).bind(body.body_address.map(|v|v.to_string())).bind(json_opt(body.name.as_ref())?).bind(json_opt(body.body_type.as_ref())?).bind(json_opt(body.sub_type.as_ref())?).bind(json_opt(body.main_star.as_ref())?).bind(json_opt(body.spectral_class.as_ref())?).bind(json_opt(body.landable.as_ref())?).bind(json_opt(body.temperature_k.as_ref())?).bind(json_opt(body.materials_percent.as_ref())?).bind(json_opt(body.parents.as_ref())?).bind(codec::extensions(&body.extensions)?).execute(&mut *db).await?;
	}
	for station in &tree.stations {
		let parent = station
			.parent_body
			.as_ref()
			.map(|v| serde_json::to_value(&v.value))
			.transpose()?;
		sqlx::query(
			"INSERT INTO edda_galaxy_v1.station_detail VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)",
		)
		.bind(w)
		.bind(&address)
		.bind(station.market_id.to_string())
		.bind(serde_json::to_value(&station.identity_support)?)
		.bind(parent.as_ref().and_then(|v| v["kind"].as_str()))
		.bind(parent.as_ref().and_then(|v| v["id"].as_str()))
		.bind(json_opt(station.parent_body.as_ref())?)
		.bind(json_opt(station.name.as_ref())?)
		.bind(json_opt(station.station_type.as_ref())?)
		.bind(json_opt(station.carrier_docking_access.as_ref())?)
		.bind(json_opt(station.services.as_ref())?)
		.bind(codec::extensions(&station.extensions)?)
		.execute(&mut *db)
		.await?;
	}
	let mut readback = unpacked(db, tree.key).await?;
	readback.bodies.sort_by(|a, b| a.identity.cmp(&b.identity));
	readback.stations.sort_by_key(|s| s.market_id);
	let mut expected = tree.clone();
	expected.bodies.sort_by(|a, b| a.identity.cmp(&b.identity));
	expected.stations.sort_by_key(|s| s.market_id);
	ensure!(
		semantic_hash(&readback)? == semantic_hash(&expected)?,
		"unpacked replacement changed semantics"
	);
	Ok(())
}

async fn remove_unpacked(db: &mut PgConnection, k: SystemKey) -> Result<()> {
	sqlx::query("DELETE FROM edda_galaxy_v1.system_detail WHERE world=$1 AND address=$2")
		.bind(world(k.world))
		.bind(k.address.to_string())
		.execute(db)
		.await?;
	Ok(())
}

/// Private transaction wrapper: all mutation paths must validate dirty chunks
/// before commit. Dropping this value leaves `SQLx` to roll back its owned work.
struct Write<'a> {
	tx: Transaction<'a, Postgres>,
	dirty: BTreeSet<(World, Cell)>,
}
impl<'a> Write<'a> {
	async fn begin(db: &'a mut PgConnection) -> Result<Self> {
		edda_pg_session::ensure_idle_connection(db).await?;
		Ok(Self {
			tx: db.begin().await?,
			dirty: BTreeSet::new(),
		})
	}
	async fn nested(tx: &'a mut Transaction<'_, Postgres>) -> Result<Self> {
		Ok(Self {
			tx: sqlx::Acquire::begin(tx).await?,
			dirty: BTreeSet::new(),
		})
	}
	async fn directory_lock(&mut self) -> Result<()> {
		sqlx::query("SELECT pg_advisory_xact_lock($1)")
			.bind(DIRECTORY_ADVISORY_LOCK)
			.execute(&mut *self.tx)
			.await?;
		Ok(())
	}

	async fn root(&mut self, w: World, c: Cell) -> Result<()> {
		sqlx::query("SELECT pg_advisory_xact_lock($1)")
			.bind(c.root_lock(w)?)
			.execute(&mut *self.tx)
			.await?;
		Ok(())
	}
	async fn lock_chunks(&mut self, w: World, cells: impl IntoIterator<Item = Cell>) -> Result<()> {
		let mut cells: Vec<_> = cells.into_iter().collect();
		cells.sort_by_key(|c| c.compact());
		cells.dedup();
		for cell in cells {
			sqlx::query(
				"SELECT cell FROM edda_galaxy_v1.chunk WHERE world=$1 AND cell=$2 FOR UPDATE",
			)
			.bind(world(w))
			.bind(cell.compact().to_vec())
			.fetch_optional(&mut *self.tx)
			.await?;
		}
		Ok(())
	}
	async fn commit(mut self) -> Result<()> {
		for (w, c) in &self.dirty {
			let all = trees(&mut self.tx, *w, *c).await?;
			for tree in all {
				let (entry, _) = directory(&mut self.tx, tree.key)
					.await?
					.context("member without directory")?;
				ensure!(c.contains(entry.position_ly)?, "member outside leaf bounds");
				let details =
					SystemDetails::from_parts(metadata(&mut self.tx, tree.key).await?, tree)?;
				codec::system_bytes(&details)?;
			}
		}
		self.finish(true).await
	}
	async fn finish(mut self, commit: bool) -> Result<()> {
		self.guard().await?;
		if commit {
			self.tx.commit().await?;
		} else {
			self.tx.rollback().await?;
		}
		Ok(())
	}
	async fn guard(&mut self) -> Result<()> {
		for (w, c) in &self.dirty {
			sqlx::query("SELECT edda_galaxy_v1.assert_chunk($1,$2)")
				.bind(world(*w))
				.bind(c.compact().to_vec())
				.execute(&mut *self.tx)
				.await?;
		}
		// Check deferred FKs without changing the outer caller's constraint modes.
		// Rolling back this empty probe savepoint undoes SET CONSTRAINTS only.
		let mut probe = sqlx::Acquire::begin(&mut self.tx).await?;
		sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
			.execute(&mut *probe)
			.await?;
		probe.rollback().await?;
		Ok(())
	}
	/// Replacements and all descendant memberships are visible at one commit.
	/// Iteration bounds stack use even for coincident positions at depth twenty.
	async fn subdivide(
		&mut self,
		w: World,
		cell: Cell,
		systems: Vec<DetailTree>,
		residencies: &BTreeMap<SystemKey, Residency>,
		in_place: Option<&DirectoryEntry>,
	) -> Result<()> {
		let original_cell = cell;
		let mut pending = vec![(cell, systems)];
		while let Some((cell, systems)) = pending.pop() {
			if systems.is_empty() {
				self.publish(w, cell, systems, true, &BTreeSet::new())
					.await?;
				continue;
			}
			let envelope = PackedDetails {
				contract: VERSION.into(),
				systems,
			};
			let logical = encoded_bytes(&envelope, usize::MAX)?;
			let encoded = codec::packed_size(&envelope)?;
			if envelope.systems.len() == 1
				|| (envelope.systems.len() <= SPLIT_SYSTEMS && logical.max(encoded) <= SPLIT_BYTES)
			{
				let packed = envelope
					.systems
					.iter()
					.all(|tree| residencies[&tree.key] == Residency::ChunkPacked);
				let system_packed = if packed {
					BTreeSet::new()
				} else {
					envelope
						.systems
						.iter()
						.filter_map(|tree| {
							(residencies[&tree.key] != Residency::Unpacked).then_some(tree.key)
						})
						.collect()
				};
				if let Some(entry) = in_place.filter(|_| cell == original_cell && !packed) {
					let tree = envelope
						.systems
						.iter()
						.find(|tree| tree.key == entry.key)
						.context("incoming system missing from leaf")?;
					if self
						.publish_member(
							cell,
							tree,
							entry.position_ly,
							system_packed.contains(&entry.key),
							i32::try_from(envelope.systems.len())?,
						)
						.await?
					{
						continue;
					}
				}
				self.publish(w, cell, envelope.systems, packed, &system_packed)
					.await?;
				continue;
			}
			ensure!(
				cell.depth() < MAX_DEPTH,
				"unsplittable leaf exceeds targets at maximum depth"
			);
			let mut children: BTreeMap<Cell, Vec<DetailTree>> = BTreeMap::new();
			let positions = positions(
				&mut self.tx,
				w,
				envelope.systems.iter().map(|tree| tree.key),
			)
			.await?;
			for tree in envelope.systems {
				children
					.entry(child_for(cell, positions[&tree.key.address.to_string()])?)
					.or_default()
					.push(tree);
			}
			// Remove old authority before publishing children, then retain topology.
			self.publish(w, cell, vec![], true, &BTreeSet::new())
				.await?;
			let (low, high) = cell.bounds_ticks();
			sqlx::query("INSERT INTO edda_galaxy_v1.chunk VALUES($1,$2,$3,$4,public.cube($5::float8[],$6::float8[]),'internal',0,NULL,0)")
				.bind(world(w)).bind(cell.compact().to_vec()).bind(cell.readable()).bind(i16::from(cell.depth()))
				.bind(low.map(bound_ly).to_vec()).bind(high.map(bound_ly).to_vec()).execute(&mut *self.tx).await?;
			pending.extend(children);
		}
		Ok(())
	}

	// New systems in all-system-packed leaves can use the persisted envelope
	// sizes to check the exact split boundary without decoding neighbors.
	async fn append_system_packed(
		&mut self,
		cell: Cell,
		entry: &DirectoryEntry,
		details: &SystemDetails,
	) -> Result<bool> {
		let leaf: Option<(i32, i64)> = sqlx::query_as(
			"SELECT c.members, sum(p.canonical_bytes)
			 FROM edda_galaxy_v1.chunk c
			 JOIN edda_galaxy_v1.membership m USING (world, cell)
			 LEFT JOIN edda_galaxy_v1.system_packed p ON p.world=m.world AND p.address=m.address
			 WHERE c.world=$1 AND c.cell=$2 AND c.state='unpacked' AND c.members<$3
			 GROUP BY c.members HAVING count(*)=c.members AND count(p.address)=c.members",
		)
		.bind(world(entry.key.world))
		.bind(cell.compact().to_vec())
		.bind(i32::try_from(SPLIT_SYSTEMS)?)
		.fetch_optional(&mut *self.tx)
		.await?;
		let Some((members, stored_bytes)) = leaf else {
			return Ok(false);
		};
		let (_, tree) = details.clone().into_parts();
		let (payload, bytes) = system_residency::encode_single(&tree)?;
		let empty_bytes = encoded_bytes(
			&PackedDetails {
				contract: VERSION.into(),
				systems: Vec::new(),
			},
			MAX_CHUNK_BYTES,
		)?;
		// Each existing envelope contributes a comma and loses its wrapper.
		// The physical encoding also bounds logical bytes because encoding
		// extension values adds markers and JSON string escaping.
		let shared_bytes = i64::from(members) * i64::try_from(empty_bytes - 1)?;
		let leaf_bytes = stored_bytes + i64::try_from(bytes)? - shared_bytes;
		if leaf_bytes > i64::try_from(SPLIT_BYTES)? {
			return Ok(false);
		}
		put_metadata(&mut self.tx, details).await?;
		ensure!(
			self.insert_member(cell, tree.key, members + 1).await?,
			"selected leaf disappeared under the root lock"
		);
		system_residency::put_envelope(
			&mut self.tx,
			tree.key,
			region(entry.position_ly),
			payload,
			bytes,
		)
		.await?;
		Ok(true)
	}

	async fn insert_member(&mut self, cell: Cell, key: SystemKey, members: i32) -> Result<bool> {
		let inserted = sqlx::query(
			"WITH target AS (
				UPDATE edda_galaxy_v1.chunk SET members=$4
				WHERE world=$1 AND cell=$2 AND state='unpacked' RETURNING world,cell
			)
			INSERT INTO edda_galaxy_v1.membership(world,address,cell)
			SELECT world,$3,cell FROM target",
		)
		.bind(world(key.world))
		.bind(cell.compact().to_vec())
		.bind(key.address.to_string())
		.bind(members)
		.execute(&mut *self.tx)
		.await?;
		if inserted.rows_affected() == 0 {
			return Ok(false);
		}
		self.dirty.insert((key.world, cell));
		Ok(true)
	}

	// The caller holds the root and chunk locks and has detached the incoming
	// membership. Other members keep their authority and physical rows.
	async fn publish_member(
		&mut self,
		cell: Cell,
		tree: &DetailTree,
		position: PositionLy,
		packed: bool,
		members: i32,
	) -> Result<bool> {
		if !self.insert_member(cell, tree.key, members).await? {
			return Ok(false);
		}
		if packed {
			put_system_packed(&mut self.tx, tree, region(position)).await?;
		} else {
			put_unpacked(&mut self.tx, tree).await?;
		}
		Ok(true)
	}

	async fn publish(
		&mut self,
		w: World,
		cell: Cell,
		mut systems: Vec<DetailTree>,
		packed: bool,
		system_packed: &BTreeSet<SystemKey>,
	) -> Result<()> {
		self.dirty.insert((w, cell));
		let old: Vec<String> = sqlx::query_scalar(
			"SELECT address FROM edda_galaxy_v1.membership WHERE world=$1 AND cell=$2",
		)
		.bind(world(w))
		.bind(cell.compact().to_vec())
		.fetch_all(&mut *self.tx)
		.await?;
		for address in old {
			let k = key(world(w), &address)?;
			remove_unpacked(&mut self.tx, k).await?;
			// A split deletes parent membership first; packed authorities
			// follow their stable key to the children within this transaction.
			if !systems.is_empty() && !system_packed.contains(&k) {
				remove_system_packed(&mut self.tx, k).await?;
			}
		}
		sqlx::query("DELETE FROM edda_galaxy_v1.membership WHERE world=$1 AND cell=$2")
			.bind(world(w))
			.bind(cell.compact().to_vec())
			.execute(&mut *self.tx)
			.await?;
		if systems.is_empty() {
			sqlx::query("DELETE FROM edda_galaxy_v1.chunk WHERE world=$1 AND cell=$2")
				.bind(world(w))
				.bind(cell.compact().to_vec())
				.execute(&mut *self.tx)
				.await?;
			return Ok(());
		}
		systems.sort_by_key(|s| s.key);
		let mut envelope = PackedDetails {
			contract: VERSION.into(),
			systems,
		};
		envelope.normalize();
		let members = envelope.systems.iter().map(|t| t.key).collect();
		envelope.validate(w, &members)?;
		let (payload, size) = if packed {
			let payload = codec::packed(&envelope)?;
			let size = encoded_bytes(&payload, MAX_CHUNK_BYTES)?;
			(Some(payload), size)
		} else {
			(None, 0)
		};
		let (low, high) = cell.bounds_ticks();
		sqlx::query("INSERT INTO edda_galaxy_v1.chunk VALUES($1,$2,$3,$4,public.cube($5::float8[],$6::float8[]),$7,$8,$9,$10) ON CONFLICT(world,cell) DO UPDATE SET state=excluded.state,members=excluded.members,payload=excluded.payload,canonical_bytes=excluded.canonical_bytes")
			.bind(world(w)).bind(cell.compact().to_vec()).bind(cell.readable()).bind(i16::from(cell.depth())).bind(low.map(bound_ly).to_vec()).bind(high.map(bound_ly).to_vec()).bind(if packed {"packed"} else {"unpacked"}).bind(i32::try_from(envelope.systems.len())?).bind(payload).bind(i32::try_from(size)?).execute(&mut *self.tx).await?;
		let positions = if system_packed.is_empty() {
			BTreeMap::new()
		} else {
			positions(&mut self.tx, w, system_packed.iter().copied()).await?
		};
		for tree in &envelope.systems {
			sqlx::query("INSERT INTO edda_galaxy_v1.membership VALUES($1,$2,$3)")
				.bind(world(w))
				.bind(tree.key.address.to_string())
				.bind(cell.compact().to_vec())
				.execute(&mut *self.tx)
				.await?;
			if packed {
				continue;
			}
			if system_packed.contains(&tree.key) {
				put_system_packed(
					&mut self.tx,
					tree,
					region(positions[&tree.key.address.to_string()]),
				)
				.await?;
			} else {
				put_unpacked(&mut self.tx, tree).await?;
			}
		}
		Ok(())
	}
}

#[derive(Debug)]
pub struct DetailWriteReport {
	pub details_retained: bool,
	/// Explicit outstanding output: this slice does not claim market ingestion.
	pub pending_commerce: Vec<CommerceObservation>,
}
/// Reconcile and retain selected details under the same guarded spatial writer.
///
/// # Errors
/// Returns an error if the input violates detail admission or the database write fails.
pub async fn ingest_details(
	db: &mut PgConnection,
	input: &CanonicalInput,
) -> Result<DetailWriteReport> {
	input.validate()?;
	let selected = ingest(db, &input.directory, &input.directory_evidence, Some(input)).await?;
	Ok(DetailWriteReport {
		details_retained: selected,
		pending_commerce: input.commerce.clone(),
	})
}

/// Index coverage does not imply detail coverage. Existing detail trees move
/// with winning baseline geometry; new directory-only records stay tree-free.
///
/// # Errors
/// Returns an error if the directory entry or evidence is invalid or the database write fails.
pub async fn ingest_index(
	db: &mut PgConnection,
	entry: &DirectoryEntry,
	evidence: &DirectoryEvidence,
) -> Result<()> {
	ingest(db, entry, evidence, None).await?;
	Ok(())
}
async fn ingest(
	db: &mut PgConnection,
	incoming: &DirectoryEntry,
	incoming_evidence: &DirectoryEvidence,
	input: Option<&CanonicalInput>,
) -> Result<bool> {
	let mut write = Write::begin(db).await?;
	let retained = ingest_write(&mut write, incoming, incoming_evidence, input, false).await?;
	write.commit().await?;
	Ok(retained)
}
fn validate_directory(entry: &DirectoryEntry, evidence: &DirectoryEvidence) -> Result<()> {
	entry.validate()?;
	evidence.name.validate()?;
	evidence.position.validate()?;
	if let Some(source) = &evidence.source_coordinates {
		source.validate()?;
	}
	Ok(())
}
async fn ingest_write(
	write: &mut Write<'_>,
	incoming: &DirectoryEntry,
	incoming_evidence: &DirectoryEvidence,
	input: Option<&CanonicalInput>,
	prelocked: bool,
) -> Result<bool> {
	ingest_admitted(
		write,
		incoming,
		incoming_evidence,
		input,
		prelocked,
		DetailAdmission::Region18,
	)
	.await
}
enum DetailAdmission {
	Region18,
	#[cfg(test)]
	RetainedLegacy,
}
async fn ingest_admitted(
	write: &mut Write<'_>,
	incoming: &DirectoryEntry,
	incoming_evidence: &DirectoryEvidence,
	input: Option<&CanonicalInput>,
	prelocked: bool,
	admission: DetailAdmission,
) -> Result<bool> {
	validate_directory(incoming, incoming_evidence)?;
	if !prelocked {
		write.directory_lock().await?;
	}
	let mut entry = incoming.clone();
	let mut evidence = incoming_evidence.clone();
	if let Some((mut prior, mut stamps)) = directory(&mut write.tx, entry.key).await? {
		merge::directory(&mut prior, &mut stamps, &entry, &evidence)?;
		entry = prior;
		evidence = stamps;
	}
	let old_cell = membership(&mut write.tx, entry.key).await?;
	if !prelocked {
		let mut roots: BTreeSet<_> = [Cell::root_for(entry.position_ly)?].into();
		if let Some(old) = old_cell {
			roots.insert(root_cell(old)?);
		}
		for root in roots {
			write.root(entry.key.world, root).await?;
		}
	}
	let old_cell = membership(&mut write.tx, entry.key).await?;
	let new_cell = leaf(&mut write.tx, entry.key.world, entry.position_ly).await?;
	if !prelocked {
		write
			.lock_chunks(entry.key.world, old_cell.into_iter().chain([new_cell]))
			.await?;
	}
	let retained_legacy = match admission {
		DetailAdmission::Region18 => false,
		#[cfg(test)]
		DetailAdmission::RetainedLegacy => true,
	};
	let selected = old_cell.is_some()
		|| input.is_some_and(|i| retained_legacy || region(i.directory.position_ly) == Some(18));
	put_directory(&mut write.tx, &entry, &evidence).await?;
	if selected {
		write_details(write, &entry, old_cell, new_cell, input).await?;
	}
	Ok(selected)
}

async fn write_details(
	write: &mut Write<'_>,
	entry: &DirectoryEntry,
	old_cell: Option<Cell>,
	new_cell: Cell,
	input: Option<&CanonicalInput>,
) -> Result<()> {
	if old_cell.is_none()
		&& let Some(input) = input
		&& write
			.append_system_packed(new_cell, entry, &input.details)
			.await?
	{
		return Ok(());
	}
	let mut cells: BTreeMap<Cell, Vec<DetailTree>> = BTreeMap::new();
	let mut residencies = BTreeMap::new();
	let mut incoming_residency = Residency::SystemPacked;
	for cell in old_cell.into_iter().chain([new_cell]) {
		if let std::collections::btree_map::Entry::Vacant(e) = cells.entry(cell) {
			let members: Vec<(String, bool, bool)> = sqlx::query_as(
				"SELECT m.address::text,c.state='packed',p.address IS NOT NULL
				FROM edda_galaxy_v1.membership m
				JOIN edda_galaxy_v1.chunk c ON c.world=m.world AND c.cell=m.cell
				LEFT JOIN edda_galaxy_v1.system_packed p ON p.world=m.world AND p.address=m.address
				WHERE m.world=$1 AND m.cell=$2",
			)
			.bind(world(entry.key.world))
			.bind(cell.compact().to_vec())
			.fetch_all(&mut *write.tx)
			.await?;
			for (address, chunk_packed, system_packed) in members {
				let residency = if chunk_packed {
					if cell == new_cell {
						incoming_residency = Residency::ChunkPacked;
					}
					Residency::ChunkPacked
				} else if system_packed {
					Residency::SystemPacked
				} else {
					Residency::Unpacked
				};
				residencies.insert(key(world(entry.key.world), &address)?, residency);
			}
			e.insert(trees(&mut write.tx, entry.key.world, cell).await?);
		}
	}
	let old = cells.values_mut().find_map(|systems| {
		systems
			.iter()
			.position(|t| t.key == entry.key)
			.map(|i| systems.remove(i))
	});
	let details = match (old, input) {
		(Some(old), input) => {
			let prior = SystemDetails::from_parts(metadata(&mut write.tx, entry.key).await?, old)?;
			if let Some(input) = input {
				reconcile_details(&prior, &input.details)?
			} else {
				prior
			}
		}
		(None, Some(input)) => input.details.clone(),
		(None, None) => unreachable!("index-only record selected without retained details"),
	};
	put_metadata(&mut write.tx, &details).await?;
	cells
		.get_mut(&new_cell)
		.unwrap()
		.push(details.into_parts().1);
	// Remove the moving system before publishing either cell; publication order
	// must not cause a temporary duplicate primary key across old/new roots.
	remove_unpacked(&mut write.tx, entry.key).await?;
	residencies.entry(entry.key).or_insert(incoming_residency);
	sqlx::query("DELETE FROM edda_galaxy_v1.membership WHERE world=$1 AND address=$2")
		.bind(world(entry.key.world))
		.bind(entry.key.address.to_string())
		.execute(&mut *write.tx)
		.await?;
	for (cell, systems) in cells {
		write
			.subdivide(
				entry.key.world,
				cell,
				systems,
				&residencies,
				(cell == new_cell).then_some(entry),
			)
			.await?;
	}
	Ok(())
}

fn root_cell(cell: Cell) -> Result<Cell> {
	let [x, y, z] = cell.root_coordinates().map(|v| f64::from(v) * 1024.);
	Cell::root_for(PositionLy { x, y, z })
}

/// Release validates a nested savepoint; only the caller's outer commit is durable.
///
/// # Errors
/// Returns an error if directory validation, locking, or the transaction's write fails.
pub async fn ingest_index_tx(
	tx: &mut Transaction<'_, Postgres>,
	entry: &DirectoryEntry,
	evidence: &DirectoryEvidence,
) -> Result<()> {
	let mut write = Write::nested(tx).await?;
	ingest_write(&mut write, entry, evidence, None, false).await?;
	write.commit().await
}
/// Canonical validation and replacement join the caller through a savepoint.
/// Pending commerce is returned unchanged; it is not committed by this writer.
///
/// # Errors
/// Returns an error if detail validation, locking, or the transaction's write fails.
pub async fn ingest_details_tx(
	tx: &mut Transaction<'_, Postgres>,
	input: &CanonicalInput,
) -> Result<DetailWriteReport> {
	input.validate()?;
	let mut write = Write::nested(tx).await?;
	let retained = ingest_write(
		&mut write,
		&input.directory,
		&input.directory_evidence,
		Some(input),
		false,
	)
	.await?;
	write.commit().await?;
	Ok(DetailWriteReport {
		details_retained: retained,
		pending_commerce: input.commerce.clone(),
	})
}

/// Test-only conversion composition. The dedicated caller acquires the old
/// session exclusion BEFORE BEGIN, then MARKET before entering this fresh writer.
/// Full operational conversion/progress binding is gated separately.
#[cfg(test)]
pub(super) async fn ingest_retained_details_tx(
	tx: &mut Transaction<'_, Postgres>,
	ready: &super::legacy_adapter::Ready,
) -> Result<DetailWriteReport> {
	let input = ready.input();
	let reference = ready.reference();
	input.validate()?;
	ensure!(
		input.directory.key == reference.key && reference.key.world == World::Live,
		"retained conversion identity mismatch"
	);
	ensure!(
		input.commerce.is_empty(),
		"retained commerce conversion not released"
	);
	let isolation: String = sqlx::query_scalar("SELECT current_setting('transaction_isolation')")
		.fetch_one(&mut **tx)
		.await?;
	ensure!(
		matches!(isolation.as_str(), "repeatable read" | "serializable"),
		"retained conversion requires a repeatable snapshot"
	);
	let held:(bool,bool,bool)=sqlx::query_as("WITH own AS (SELECT ((classid::bigint<<32)|objid::bigint) AS key FROM pg_catalog.pg_locks WHERE pid=pg_backend_pid() AND locktype='advisory' AND objsubid=1 AND granted AND mode='ExclusiveLock') SELECT EXISTS(SELECT 1 FROM own WHERE key=3671360037),EXISTS(SELECT 1 FROM own WHERE key=$1),EXISTS(SELECT 1 FROM own WHERE key=$2 OR key>>47=17732)")
		.bind(MARKET_ADVISORY_LOCK).bind(DIRECTORY_ADVISORY_LOCK).fetch_one(&mut **tx).await?;
	ensure!(
		held.0 && held.1 && !held.2,
		"retained conversion exclusion or lock order missing"
	);
	let current: Option<(String, i32)> = sqlx::query_as(
		"SELECT chunk,ordinal FROM edda_galaxy.system_record_location WHERE address=$1",
	)
	.bind(reference.key.address.to_string())
	.fetch_optional(&mut **tx)
	.await?;
	ensure!(
		current == Some((reference.chunk.clone(), i32::from(reference.ordinal))),
		"retained conversion reference mismatch"
	);
	let mut write = Write::nested(tx).await?;
	let retained = ingest_admitted(
		&mut write,
		&input.directory,
		&input.directory_evidence,
		Some(input),
		false,
		DetailAdmission::RetainedLegacy,
	)
	.await?;
	write.commit().await?;
	Ok(DetailWriteReport {
		details_retained: retained,
		pending_commerce: Vec::new(),
	})
}

/// Bounded source-ordered batch. New unique identities use bulk SQL; any retained
/// or repeated identity uses the exact single-row reducer/move implementation.
/// Release is atomic within the caller; durability requires its outer commit.
///
/// # Errors
/// Returns an error if any entry or evidence fails validation or the batch cannot be locked and
/// written.
pub async fn ingest_index_batch_tx(
	tx: &mut Transaction<'_, Postgres>,
	entries: &[(DirectoryEntry, DirectoryEvidence)],
) -> Result<()> {
	ensure!(
		(1..=1024).contains(&entries.len()),
		"index batch requires 1..1024 records"
	);
	encoded_bytes(&entries, 8 * 1024 * 1024)?;
	for (entry, evidence) in entries {
		validate_directory(entry, evidence)?;
	}
	let mut write = Write::nested(tx).await?;
	write.directory_lock().await?;
	let worlds: Vec<_> = entries
		.iter()
		.map(|(e, _)| world(e.key.world).to_owned())
		.collect();
	let addresses: Vec<_> = entries
		.iter()
		.map(|(e, _)| e.key.address.to_string())
		.collect();
	let retained: Vec<(String,String)> = sqlx::query_as("SELECT s.world::text,s.address::text FROM edda_galaxy_v1.system_index s JOIN unnest($1::text[],$2::text[]) i(w,a) ON s.world=i.w AND s.address=i.a")
		.bind(&worlds).bind(&addresses).fetch_all(&mut *write.tx).await?;
	let unique: BTreeSet<_> = entries.iter().map(|(e, _)| e.key).collect();
	if retained.is_empty() && unique.len() == entries.len() {
		// Directory exclusion proves these distinct keys cannot have retained
		// membership. Other directory writers cannot introduce them, and spatial
		// writers on existing systems cannot change that proof. No spatial lookup
		// or root/chunk exclusion is needed for this index-only branch.
		put_new_directories(&mut write.tx, entries).await?;
		return write.commit().await;
	}
	let mut roots = BTreeSet::new();
	for (entry, _) in entries {
		roots.insert((entry.key.world, Cell::root_for(entry.position_ly)?));
	}
	let mut cells: BTreeMap<World, BTreeSet<Cell>> = BTreeMap::new();
	for (w, a) in &retained {
		let key = key(w, a)?;
		// Include old winning geometry, even when a stale incoming position loses.
		if let Some((prior, _)) = directory(&mut write.tx, key).await? {
			roots.insert((key.world, Cell::root_for(prior.position_ly)?));
		}
		if let Some(cell) = membership(&mut write.tx, key).await? {
			roots.insert((key.world, root_cell(cell)?));
			cells.entry(key.world).or_default().insert(cell);
		}
	}
	for (w, c) in roots {
		write.root(w, c).await?;
	}
	// Resolve after root exclusion, including all possible intermediate winners.
	let mut cache = BTreeMap::new();
	for (entry, _) in entries {
		cells.entry(entry.key.world).or_default().insert(
			leaf_cached(
				&mut write.tx,
				entry.key.world,
				entry.position_ly,
				&mut cache,
			)
			.await?,
		);
	}
	for (w, cs) in cells {
		write.lock_chunks(w, cs).await?;
	}
	for (entry, evidence) in entries {
		ingest_write(&mut write, entry, evidence, None, true).await?;
	}
	write.commit().await
}

/// Called only with directory exclusion and verified all-new, distinct keys.
async fn put_new_directories(
	db: &mut PgConnection,
	entries: &[(DirectoryEntry, DirectoryEvidence)],
) -> Result<()> {
	let records: Vec<_> = entries
		.iter()
		.map(|(_, e)| DirectoryRecord::new(e))
		.collect::<Result<_>>()?;
	let grouped: BTreeMap<_, _> = records
		.iter()
		.map(|r| (r.descriptor_hash.clone(), r))
		.collect();
	let mut insert = sqlx::QueryBuilder::<Postgres>::new(
		"INSERT INTO edda_galaxy_v1.source_descriptor(descriptor_hash,source,source_schema,transformation,artifact_sha256,record_digest_scope) ",
	);
	insert.push_values(grouped.values(), |mut row, r| {
		row.push("decode(")
			.push_bind_unseparated(&r.descriptor_hash)
			.push_unseparated(",'hex')")
			.push_bind(&r.base.source)
			.push_bind(&r.base.source_schema)
			.push_bind(&r.base.transformation)
			.push("decode(")
			.push_bind_unseparated(&r.base.artifact_sha256)
			.push_unseparated(",'hex')")
			.push_bind(
				serde_json::to_value(r.base.record_digest_scope)
					.expect("enum serialization")
					.as_str()
					.unwrap()
					.to_owned(),
			);
	});
	insert.push(" ON CONFLICT(descriptor_hash) DO NOTHING");
	insert.build().execute(&mut *db).await?;
	let hashes: Vec<_> = grouped.keys().cloned().collect();
	let ids: BTreeMap<String,i32> = sqlx::query_as::<_,(String,i32)>("SELECT encode(descriptor_hash,'hex'),id FROM edda_galaxy_v1.source_descriptor WHERE descriptor_hash IN (SELECT decode(h,'hex') FROM unnest($1::text[]) h)")
		.bind(hashes).fetch_all(&mut *db).await?.into_iter().collect();
	let mut index = sqlx::QueryBuilder::<Postgres>::new("INSERT INTO edda_galaxy_v1.system_index ");
	index.push_values(entries, |mut row, (e, _)| {
		row.push_bind(world(e.key.world))
			.push_bind(e.key.address.to_string())
			.push_bind(&e.name)
			.push_bind(e.position_ly.x)
			.push_bind(e.position_ly.y)
			.push_bind(e.position_ly.z);
	});
	index.build().execute(&mut *db).await?;
	let mut evidence =
		sqlx::QueryBuilder::<Postgres>::new("INSERT INTO edda_galaxy_v1.directory_evidence ");
	evidence.push_values(entries.iter().zip(&records), |mut row, ((e, _), r)| {
		row.push_bind(world(e.key.world))
			.push_bind(e.key.address.to_string())
			.push_bind(ids[&r.descriptor_hash])
			.push("decode(")
			.push_bind_unseparated(&r.base.record_sha256)
			.push_unseparated(",'hex')")
			.push_bind(r.seconds)
			.push_bind(r.nanos)
			.push_bind(&r.base.original_timestamp)
			.push_bind(&r.exceptions)
			.push_bind(&r.coordinates);
	});
	evidence.build().execute(db).await?;
	Ok(())
}

/// # Errors
/// Returns an error if the chunk cannot be decoded, validated, locked, or re-encoded in the
/// requested representation.
pub async fn set_packed(db: &mut PgConnection, w: World, cell: Cell, packed: bool) -> Result<()> {
	let mut write = Write::begin(db).await?;
	write.root(w, cell).await?;
	write.lock_chunks(w, [cell]).await?;
	let trees = trees(&mut write.tx, w, cell).await?;
	ensure!(!trees.is_empty(), "chunk not found");
	write
		.publish(w, cell, trees, packed, &BTreeSet::new())
		.await?;
	write.commit().await
}
pub(super) async fn details(db: &mut PgConnection, k: SystemKey) -> Result<Option<SystemDetails>> {
	let Some(cell) = membership(db, k).await? else {
		return Ok(None);
	};
	let tree = match system_residency::chunk_state(db, k.world, cell)
		.await?
		.as_str()
	{
		"packed" => trees(db, k.world, cell)
			.await?
			.into_iter()
			.find(|t| t.key == k)
			.context("membership without details")?,
		"unpacked" => member_tree(db, k).await?,
		_ => anyhow::bail!("membership outside a detail leaf"),
	};
	Ok(Some(SystemDetails::from_parts(
		metadata(db, k).await?,
		tree,
	)?))
}

#[cfg(test)]
#[path = "spatial_tests.rs"]
mod spatial_tests;

#[cfg(test)]
#[path = "import_storage_tests.rs"]
mod import_storage_tests;
