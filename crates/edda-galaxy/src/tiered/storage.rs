use super::*;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::de::DeserializeOwned;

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
fn json_opt<T: serde::Serialize>(value: &Option<T>) -> Result<Option<Value>> {
	value
		.as_ref()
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
				row.get::<i32, _>("base_observed_nanos") as u32,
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
async fn put_directory(
	db: &mut PgConnection,
	entry: &DirectoryEntry,
	evidence: &DirectoryEvidence,
) -> Result<()> {
	let base = evidence
		.name
		.support
		.first()
		.context("directory source missing")?;
	let descriptor = json!({"source":base.source,"source_schema":base.source_schema,"transformation":base.transformation,"artifact_sha256":base.artifact_sha256,"record_digest_scope":base.record_digest_scope});
	let descriptor_hash = semantic_hash(&descriptor)?;
	let existing: Option<i32> = sqlx::query_scalar(
		"SELECT id FROM edda_galaxy_v1.source_descriptor WHERE descriptor_hash=decode($1,'hex')",
	)
	.bind(&descriptor_hash)
	.fetch_optional(&mut *db)
	.await?;
	let descriptor_id: i32 = if let Some(id) = existing {
		id
	} else {
		sqlx::query_scalar("INSERT INTO edda_galaxy_v1.source_descriptor(descriptor_hash,source,source_schema,transformation,artifact_sha256,record_digest_scope) VALUES(decode($1,'hex'),$2,$3,$4,decode($5,'hex'),$6) RETURNING id")
			.bind(&descriptor_hash).bind(&base.source).bind(&base.source_schema).bind(&base.transformation).bind(&base.artifact_sha256).bind(serde_json::to_value(base.record_digest_scope)?.as_str().unwrap()).fetch_one(&mut *db).await?
	};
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
	sqlx::query("INSERT INTO edda_galaxy_v1.system_index VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(world,address) DO UPDATE SET name=excluded.name,x=excluded.x,y=excluded.y,z=excluded.z")
		.bind(world(entry.key.world)).bind(entry.key.address.to_string()).bind(&entry.name).bind(entry.position_ly.x).bind(entry.position_ly.y).bind(entry.position_ly.z).execute(&mut *db).await?;
	sqlx::query("INSERT INTO edda_galaxy_v1.directory_evidence VALUES($1,$2,$3,decode($4,'hex'),$5,$6,$7,$8,$9) ON CONFLICT(world,address) DO UPDATE SET base_source=excluded.base_source,base_record_sha256=excluded.base_record_sha256,base_observed_seconds=excluded.base_observed_seconds,base_observed_nanos=excluded.base_observed_nanos,base_original_timestamp=excluded.base_original_timestamp,exceptions=excluded.exceptions,source_coordinates=excluded.source_coordinates")
		.bind(world(entry.key.world)).bind(entry.key.address.to_string()).bind(descriptor_id).bind(&base.record_sha256).bind(time.as_ref().map(|t|t.timestamp())).bind(time.as_ref().map(|t|t.timestamp_subsec_nanos() as i32)).bind(&base.original_timestamp).bind(Value::Object(exceptions)).bind(evidence.source_coordinates.as_ref().map(|v|serde_json::to_string(v).map(Value::String)).transpose()?).execute(db).await?;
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
		.bind(world(d.key.world)).bind(d.key.address.to_string()).bind(json_opt(&d.metadata.primary_star_class)?).bind(d.metadata.primary_star_class_ambiguous).bind(json_opt(&d.metadata.population)?).bind(json_opt(&d.metadata.allegiance)?).bind(json_opt(&d.metadata.government)?).bind(codec::extensions(&d.metadata.extensions)?).execute(db).await?;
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
		let mut systems = Vec::new();
		for k in &keys {
			systems.push(unpacked(db, *k).await?);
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
	let mut cell = Cell::root_for(position)?;
	loop {
		let state: Option<String> =
			sqlx::query_scalar("SELECT state FROM edda_galaxy_v1.chunk WHERE world=$1 AND cell=$2")
				.bind(world(w))
				.bind(cell.compact().to_vec())
				.fetch_optional(&mut *db)
				.await?;
		if state.as_deref() != Some("internal") {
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
		(bodies.len(), stations.len()) == (counts.0 as usize, counts.1 as usize),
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
		.bind(tree.bodies.len() as i32)
		.bind(tree.stations.len() as i32)
		.execute(&mut *db)
		.await?;
	for body in &tree.bodies {
		let id = serde_json::to_value(&body.identity)?;
		sqlx::query("INSERT INTO edda_galaxy_v1.body_detail VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)")
			.bind(w).bind(&address).bind(id["kind"].as_str().unwrap()).bind(id["id"].as_str().unwrap()).bind(serde_json::to_value(&body.identity_support)?).bind(body.body_address.map(|v|v.to_string())).bind(json_opt(&body.name)?).bind(json_opt(&body.body_type)?).bind(json_opt(&body.sub_type)?).bind(json_opt(&body.main_star)?).bind(json_opt(&body.spectral_class)?).bind(json_opt(&body.landable)?).bind(json_opt(&body.temperature_k)?).bind(json_opt(&body.materials_percent)?).bind(json_opt(&body.parents)?).bind(codec::extensions(&body.extensions)?).execute(&mut *db).await?;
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
		.bind(json_opt(&station.parent_body)?)
		.bind(json_opt(&station.name)?)
		.bind(json_opt(&station.station_type)?)
		.bind(json_opt(&station.carrier_docking_access)?)
		.bind(json_opt(&station.services)?)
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

/// Private transaction wrapper: all mutation paths must validate dirty chunks
/// before commit. Dropping this value leaves SQLx to roll back its owned work.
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
			sqlx::query("SELECT edda_galaxy_v1.assert_chunk($1,$2)")
				.bind(world(*w))
				.bind(c.compact().to_vec())
				.execute(&mut *self.tx)
				.await?;
		}
		sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
			.execute(&mut *self.tx)
			.await?;
		self.tx.commit().await?;
		Ok(())
	}
	/// Replacements and all descendant memberships are visible at one commit.
	/// Iteration bounds stack use even for coincident positions at depth twenty.
	async fn subdivide(&mut self, w: World, cell: Cell, systems: Vec<DetailTree>) -> Result<()> {
		let mut pending = vec![(cell, systems)];
		while let Some((cell, systems)) = pending.pop() {
			if systems.is_empty() {
				self.publish(w, cell, systems, true).await?;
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
				self.publish(w, cell, envelope.systems, true).await?;
				continue;
			}
			ensure!(
				cell.depth() < MAX_DEPTH,
				"unsplittable leaf exceeds targets at maximum depth"
			);
			let mut children: BTreeMap<Cell, Vec<DetailTree>> = BTreeMap::new();
			for tree in envelope.systems {
				let (entry, _) = directory(&mut self.tx, tree.key)
					.await?
					.context("member without directory")?;
				children
					.entry(child_for(cell, entry.position_ly)?)
					.or_default()
					.push(tree);
			}
			// Remove old authority before publishing children, then retain topology.
			self.publish(w, cell, vec![], true).await?;
			let (low, high) = cell.bounds_ticks();
			sqlx::query("INSERT INTO edda_galaxy_v1.chunk VALUES($1,$2,$3,$4,public.cube($5::float8[],$6::float8[]),'internal',0,NULL,0)")
				.bind(world(w)).bind(cell.compact().to_vec()).bind(cell.readable()).bind(i16::from(cell.depth()))
				.bind(low.map(|v|v as f64/1024.).to_vec()).bind(high.map(|v|v as f64/1024.).to_vec()).execute(&mut *self.tx).await?;
			pending.extend(children);
		}
		Ok(())
	}

	async fn publish(
		&mut self,
		w: World,
		cell: Cell,
		mut systems: Vec<DetailTree>,
		packed: bool,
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
			sqlx::query("DELETE FROM edda_galaxy_v1.system_detail WHERE world=$1 AND address=$2")
				.bind(world(w))
				.bind(address)
				.execute(&mut *self.tx)
				.await?;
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
		let payload = codec::packed(&envelope)?;
		let size = encoded_bytes(&payload, MAX_CHUNK_BYTES)?;
		let (low, high) = cell.bounds_ticks();
		sqlx::query("INSERT INTO edda_galaxy_v1.chunk VALUES($1,$2,$3,$4,public.cube($5::float8[],$6::float8[]),$7,$8,$9,$10) ON CONFLICT(world,cell) DO UPDATE SET state=excluded.state,members=excluded.members,payload=excluded.payload,canonical_bytes=excluded.canonical_bytes")
			.bind(world(w)).bind(cell.compact().to_vec()).bind(cell.readable()).bind(i16::from(cell.depth())).bind(low.map(|v|v as f64/1024.).to_vec()).bind(high.map(|v|v as f64/1024.).to_vec()).bind(if packed {"packed"} else {"unpacked"}).bind(envelope.systems.len() as i32).bind(packed.then_some(payload)).bind(if packed {size as i32}else{0}).execute(&mut *self.tx).await?;
		for tree in &envelope.systems {
			sqlx::query("INSERT INTO edda_galaxy_v1.membership VALUES($1,$2,$3)")
				.bind(world(w))
				.bind(tree.key.address.to_string())
				.bind(cell.compact().to_vec())
				.execute(&mut *self.tx)
				.await?;
			if !packed {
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
	incoming.validate()?;
	incoming_evidence.name.validate()?;
	incoming_evidence.position.validate()?;
	if let Some(source) = &incoming_evidence.source_coordinates {
		source.validate()?;
	}

	let mut write = Write::begin(db).await?;
	sqlx::query("SELECT pg_advisory_xact_lock($1)")
		.bind(DIRECTORY_ADVISORY_LOCK)
		.execute(&mut *write.tx)
		.await?;
	let mut entry = incoming.clone();
	let mut evidence = incoming_evidence.clone();
	if let Some((mut prior, mut stamps)) = directory(&mut write.tx, entry.key).await? {
		merge::directory(&mut prior, &mut stamps, &entry, &evidence)?;
		entry = prior;
		evidence = stamps;
	}
	let old_cell = membership(&mut write.tx, entry.key).await?;
	let new_root = Cell::root_for(entry.position_ly)?;
	let mut roots: BTreeSet<_> = [new_root].into();
	if let Some(old) = old_cell {
		roots.insert(Cell::root_for(PositionLy {
			x: old.root_coordinates()[0] as f64 * 1024.,
			y: old.root_coordinates()[1] as f64 * 1024.,
			z: old.root_coordinates()[2] as f64 * 1024.,
		})?);
	}
	for root in roots {
		write.root(entry.key.world, root).await?;
	}
	let old_cell = membership(&mut write.tx, entry.key).await?;
	let new_cell = leaf(&mut write.tx, entry.key.world, entry.position_ly).await?;
	write
		.lock_chunks(entry.key.world, old_cell.into_iter().chain([new_cell]))
		.await?;
	let selected =
		old_cell.is_some() || input.is_some_and(|i| region(i.directory.position_ly) == Some(18));
	put_directory(&mut write.tx, &entry, &evidence).await?;
	if selected {
		let mut cells: BTreeMap<Cell, Vec<DetailTree>> = BTreeMap::new();
		for cell in old_cell.into_iter().chain([new_cell]) {
			if let std::collections::btree_map::Entry::Vacant(e) = cells.entry(cell) {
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
				let prior =
					SystemDetails::from_parts(metadata(&mut write.tx, entry.key).await?, old)?;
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
		sqlx::query("DELETE FROM edda_galaxy_v1.system_detail WHERE world=$1 AND address=$2")
			.bind(world(entry.key.world))
			.bind(entry.key.address.to_string())
			.execute(&mut *write.tx)
			.await?;
		sqlx::query("DELETE FROM edda_galaxy_v1.membership WHERE world=$1 AND address=$2")
			.bind(world(entry.key.world))
			.bind(entry.key.address.to_string())
			.execute(&mut *write.tx)
			.await?;
		for (cell, systems) in cells {
			write.subdivide(entry.key.world, cell, systems).await?;
		}
	}
	write.commit().await?;
	Ok(selected)
}
pub async fn set_packed(db: &mut PgConnection, w: World, cell: Cell, packed: bool) -> Result<()> {
	let mut write = Write::begin(db).await?;
	write.root(w, cell).await?;
	write.lock_chunks(w, [cell]).await?;
	let trees = trees(&mut write.tx, w, cell).await?;
	ensure!(!trees.is_empty(), "chunk not found");
	write.publish(w, cell, trees, packed).await?;
	write.commit().await
}
pub(super) async fn details(db: &mut PgConnection, k: SystemKey) -> Result<Option<SystemDetails>> {
	let Some(cell) = membership(db, k).await? else {
		return Ok(None);
	};
	let tree = trees(db, k.world, cell)
		.await?
		.into_iter()
		.find(|t| t.key == k)
		.context("membership without details")?;
	Ok(Some(SystemDetails::from_parts(
		metadata(db, k).await?,
		tree,
	)?))
}

#[cfg(test)]
#[path = "spatial_tests.rs"]
mod spatial_tests;
