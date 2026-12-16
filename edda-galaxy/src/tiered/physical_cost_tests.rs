//! Synthetic physical experiments only; diagnostic views are NOT runtime schemas.
use super::super::*;
use crate::test_footprint as footprint;
use edda_test_support::{IsolatedDatabase, IsolatedPostgres};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
type Pair = (DirectoryEntry, DirectoryEvidence);
const FIXTURE: &str =
	include_str!("../../../edda-galaxy-contract/tests/fixtures/directory-physical-cost.json");
#[derive(Clone, Copy, Debug, PartialEq)]
enum Model {
	Reference,
	Compact,
	Fused,
}
impl Model {
	fn name(self) -> &'static str {
		match self {
			Self::Reference => "reference",
			Self::Compact => "compact",
			Self::Fused => "fused",
		}
	}
	fn table(self) -> &'static str {
		match self {
			Self::Reference => "edda_galaxy_v1.system_index",
			Self::Compact => "edda_cost.system_index",
			Self::Fused => "edda_cost.directory",
		}
	}
	fn evidence(self) -> &'static str {
		match self {
			Self::Reference => "edda_galaxy_v1.directory_evidence",
			Self::Compact => "edda_cost.directory_evidence",
			Self::Fused => "edda_cost.directory",
		}
	}
}
fn code(w: World) -> i16 {
	match w {
		World::Live => 0,
		World::Legacy => 1,
		World::Unknown => 2,
	}
}
fn pair(raw: &str, w: World) -> Result<Pair> {
	spansh_directory_with_raw_digest(
		&serde_json::from_str(raw)?,
		w,
		None,
		&format!("{:x}", Sha256::digest(raw.as_bytes())),
	)
}
struct Inputs {
	pairs: Vec<Pair>,
	raw_bytes: usize,
	typed_bytes: usize,
	initial_hash: String,
	churn_hash: String,
}
fn inputs() -> Result<Inputs> {
	let fixture: Value = serde_json::from_str(FIXTURE)?;
	ensure!(
		fixture["world_codes"] == json!({"live":0,"legacy":1,"unknown":2}),
		"world mapping fixture"
	);
	let mut pairs = Vec::new();
	let mut raw_bytes = 0;
	let mut raw_lengths = Vec::new();
	for w in [World::Live, World::Legacy, World::Unknown] {
		for v in fixture["vectors"].as_array().context("fixture vectors")? {
			let raw = v["raw"].as_str().context("fixture raw")?;
			ensure!(
				format!("{:x}", Sha256::digest(raw.as_bytes())) == v["raw_sha256"],
				"fixture witness"
			);
			let p = pair(raw, w)?;
			ensure!(
				json!(p.1.name.observed_at) == v["expected"]["name_observed_at"]
					&& json!(p.1.position.observed_at) == v["expected"]["position_observed_at"],
				"shared clock witness"
			);
			ensure!(
				p.0.key.address.to_string() == v["expected"]["address"]
					&& json!(p.1.source_coordinates.is_some())
						== v["expected"]["source_coordinates_present"],
				"shared identity/coordinate witness"
			);
			pairs.push(p);
			raw_bytes += raw.len();
			raw_lengths.push(raw.len());
		}
	}
	for i in 0..885u64 {
		let raw = serde_json::to_string(
			&json!({"id64":1000+i,"name":format!("Generated {} {}",i%23,"q".repeat((i%47) as usize)),"coords":{"x":(f64::from(u32::try_from(i).expect("bounded fixture value"))-442.)*32.,"y":f64::from(u32::try_from(i%19).expect("bounded fixture value"))*-0.125,"z":f64::from(u32::try_from(i%41).expect("bounded fixture value"))*1024.},"date":"2026-10-18T00:00:00Z"}),
		)?;
		pairs.push(pair(
			&raw,
			[World::Live, World::Legacy, World::Unknown]
				[usize::try_from(i).expect("bounded fixture value") % 3],
		)?);
		raw_bytes += raw.len();
		raw_lengths.push(raw.len());
	}
	let initial_hash = semantic_hash(&pairs)?;
	// Preserve deterministic source order, including all shared vector identities.
	for i in 0..100usize {
		let base_index = if i < 15 { i } else { 15 + (i - 15) * 7 };
		let base = pairs[base_index].clone();
		let e = &base.0;
		let mut raw = json!({"id64":e.key.address.to_string(),"name":e.name,"coords":{"x":e.position_ly.x,"y":e.position_ly.y,"z":e.position_ly.z},"date":"2026-10-18T00:00:00Z"});
		match i % 6 {
			0 => {
				pairs.push(base);
				raw_bytes += raw_lengths[base_index];
				raw_lengths.push(raw_lengths[base_index]);
				continue;
			}
			1 => {
				raw["name"] = json!(format!("Changed {i}"));
				raw["coords"]["x"] = json!(-0.0);
				raw["timestamps"] = json!({"name":"2026-10-17T00:00:00Z","coords":"2026-10-20T00:00:00.123456789Z"});
			}
			2 => {
				raw["name"] = json!(format!("Newer {i}"));
				raw["timestamps"] =
					json!({"name":"2026-10-21T00:00:00Z","coords":"2026-10-16T00:00:00Z"});
			}
			3 => {
				raw["date"] = json!("2026-10-18T01:00:00+01:00");
				raw["witness_only"] = json!(i);
			}
			4 => {
				raw["name"] = json!(format!("Conflicting tie {i}"));
				raw["coords"] = serde_json::from_str(
					r#"{"x":-0.0,"y":1000.0000000000000000001,"z":0.00000000000000000001}"#,
				)?;
			}
			_ => {
				raw["date"] = Value::Null;
			}
		}
		let raw = serde_json::to_string(&raw)?;
		raw_bytes += raw.len();
		raw_lengths.push(raw.len());
		pairs.push(pair(&raw, e.key.world)?);
	}
	let typed_bytes = serde_json::to_vec(&pairs)?.len();
	ensure!(
		pairs.len() == 1000 && raw_bytes <= 2 * 1024 * 1024 && typed_bytes <= 2 * 1024 * 1024,
		"input bounds"
	);
	let churn_hash = semantic_hash(&&pairs[900..])?;
	Ok(Inputs {
		pairs,
		raw_bytes,
		typed_bytes,
		initial_hash,
		churn_hash,
	})
}
fn fold(expected: &mut BTreeMap<SystemKey, Pair>, pairs: &[Pair]) -> Result<()> {
	for (e, ev) in pairs {
		if let Some((prior, proof)) = expected.get_mut(&e.key) {
			merge::directory(prior, proof, e, ev)?;
		} else {
			expected.insert(e.key, (e.clone(), ev.clone()));
		}
	}
	Ok(())
}
async fn install(db: &mut PgConnection, model: Model) -> Result<()> {
	use std::fmt::Write as _;
	if model == Model::Reference {
		return Ok(());
	}
	let (w, a) = if model == Model::Compact {
		("smallint CHECK(world IN (0,1,2))", "bigint")
	} else {
		("edda_galaxy_v1.world", "edda_galaxy_v1.game_id")
	};
	let basic = format!(
		"world {w} NOT NULL,address {a} NOT NULL,name text NOT NULL CHECK(name<>''),x double precision NOT NULL CHECK(x BETWEEN -10000000 AND 10000000),y double precision NOT NULL CHECK(y BETWEEN -10000000 AND 10000000),z double precision NOT NULL CHECK(z BETWEEN -10000000 AND 10000000)"
	);
	let evidence = "base_source integer NOT NULL REFERENCES edda_galaxy_v1.source_descriptor,base_record_sha256 bytea NOT NULL CHECK(octet_length(base_record_sha256)=32),base_observed_seconds bigint,base_observed_nanos integer CHECK(base_observed_nanos BETWEEN 0 AND 999999999),base_original_timestamp text,exceptions jsonb NOT NULL DEFAULT '{}',source_coordinates jsonb,CHECK((base_observed_seconds IS NULL)=(base_observed_nanos IS NULL))";
	let mut ddl="ALTER TABLE edda_galaxy_v1.system_index RENAME TO empty_system_index; ALTER TABLE edda_galaxy_v1.directory_evidence RENAME TO empty_directory_evidence; CREATE SCHEMA edda_cost; REVOKE ALL ON SCHEMA edda_cost FROM PUBLIC;".to_owned();
	if model == Model::Compact {
		write!(
			ddl,
			"CREATE TABLE {}({basic},PRIMARY KEY(world,address));CREATE TABLE {}(world {w} NOT NULL,address {a} NOT NULL,{evidence},PRIMARY KEY(world,address),FOREIGN KEY(world,address) REFERENCES {});",
			model.table(),
			model.evidence(),
			model.table()
		)?;
	} else {
		write!(
			ddl,
			"CREATE TABLE {}({basic},{evidence},PRIMARY KEY(world,address));",
			model.table()
		)?;
	}
	write!(
		ddl,
		"CREATE INDEX directory_name ON {}(world,lower(name));CREATE INDEX directory_xyz ON {} USING gist(public.cube_enlarge(public.cube(ARRAY[x,y,z]),0.0009765625,3));",
		model.table(),
		model.table()
	)?;
	let keys = if model == Model::Compact {
		"(CASE world WHEN 0 THEN 'live' WHEN 1 THEN 'legacy' WHEN 2 THEN 'unknown' END)::edda_galaxy_v1.world AS world,(CASE WHEN address<0 THEN address::numeric+18446744073709551616::numeric ELSE address::numeric END)::text::edda_galaxy_v1.game_id AS address"
	} else {
		"world,address"
	};
	write!(
		ddl,
		"CREATE VIEW edda_galaxy_v1.system_index AS SELECT {keys},name,x,y,z FROM {};CREATE VIEW edda_galaxy_v1.directory_evidence AS SELECT {keys},base_source,base_record_sha256,base_observed_seconds,base_observed_nanos,base_original_timestamp,exceptions,source_coordinates FROM {};REVOKE ALL ON ALL TABLES IN SCHEMA edda_cost FROM PUBLIC;REVOKE ALL ON edda_galaxy_v1.system_index,edda_galaxy_v1.directory_evidence FROM PUBLIC;",
		model.table(),
		model.evidence()
	)?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(ddl))
		.execute(&mut *db)
		.await?;
	ensure!(
		audit_tiered(db).await.is_err(),
		"diagnostic adapter must fail runtime audit"
	);
	Ok(())
}
fn keys(q: &mut sqlx::QueryBuilder<Postgres>, model: Model, e: &DirectoryEntry) {
	if model == Model::Compact {
		q.push_bind(code(e.key.world))
			.push(",")
			.push_bind(address_bits(e.key.address));
	} else {
		q.push_bind(world(e.key.world).to_owned())
			.push(",")
			.push_bind(e.key.address.to_string());
	}
}
async fn write(tx: &mut Transaction<'_, Postgres>, model: Model, pairs: &[Pair]) -> Result<()> {
	ensure!(
		!pairs.is_empty()
			&& pairs.len() <= 1024
			&& serde_json::to_vec(pairs)?.len() <= 8 * 1024 * 1024,
		"batch bounds"
	);
	if model == Model::Reference {
		return ingest_index_batch_tx(tx, pairs).await;
	}
	for (incoming, proof) in pairs {
		let (e, ev) = if let Some((mut e, mut ev)) = directory(tx, incoming.key).await? {
			merge::directory(&mut e, &mut ev, incoming, proof)?;
			(e, ev)
		} else {
			(incoming.clone(), proof.clone())
		};
		let record = DirectoryRecord::new(&ev)?;
		let source = descriptor(tx, &record).await?;
		let mut q = sqlx::QueryBuilder::new(format!(
			"INSERT INTO {} (world,address,name,x,y,z",
			model.table()
		));
		if model == Model::Fused {
			q.push(",base_source,base_record_sha256,base_observed_seconds,base_observed_nanos,base_original_timestamp,exceptions,source_coordinates");
		}
		q.push(") VALUES (");
		keys(&mut q, model, &e);
		q.push(",")
			.push_bind(e.name.clone())
			.push(",")
			.push_bind(e.position_ly.x)
			.push(",")
			.push_bind(e.position_ly.y)
			.push(",")
			.push_bind(e.position_ly.z);
		if model == Model::Fused {
			q.push(",")
				.push_bind(source)
				.push(",decode(")
				.push_bind(record.base.record_sha256.clone())
				.push(",'hex'),")
				.push_bind(record.seconds)
				.push(",")
				.push_bind(record.nanos)
				.push(",")
				.push_bind(record.base.original_timestamp.clone())
				.push(",")
				.push_bind(record.exceptions.clone())
				.push(",")
				.push_bind(record.coordinates.clone());
		}
		q.push(") ON CONFLICT(world,address) DO UPDATE SET name=excluded.name,x=excluded.x,y=excluded.y,z=excluded.z");
		if model == Model::Fused {
			q.push(",base_source=excluded.base_source,base_record_sha256=excluded.base_record_sha256,base_observed_seconds=excluded.base_observed_seconds,base_observed_nanos=excluded.base_observed_nanos,base_original_timestamp=excluded.base_original_timestamp,exceptions=excluded.exceptions,source_coordinates=excluded.source_coordinates");
		}
		q.build().execute(&mut **tx).await?;
		if model == Model::Compact {
			let mut q =
				sqlx::QueryBuilder::new(format!("INSERT INTO {} VALUES (", model.evidence()));
			keys(&mut q, model, &e);
			q.push(",").push_bind(source).push(",decode(").push_bind(&record.base.record_sha256).push(",'hex'),").push_bind(record.seconds).push(",").push_bind(record.nanos).push(",").push_bind(&record.base.original_timestamp).push(",").push_bind(&record.exceptions).push(",").push_bind(&record.coordinates).push(") ON CONFLICT(world,address) DO UPDATE SET base_source=excluded.base_source,base_record_sha256=excluded.base_record_sha256,base_observed_seconds=excluded.base_observed_seconds,base_observed_nanos=excluded.base_observed_nanos,base_original_timestamp=excluded.base_original_timestamp,exceptions=excluded.exceptions,source_coordinates=excluded.source_coordinates");
			q.build().execute(&mut **tx).await?;
		}
	}
	Ok(())
}
async fn check(db: &mut PgConnection, expected: &BTreeMap<SystemKey, Pair>) -> Result<()> {
	for (key, pair) in expected {
		let actual = directory(db, *key)
			.await?
			.context("missing diagnostic identity")?;
		ensure!(
			serde_json::to_vec(&actual)? == serde_json::to_vec(pair)?,
			"canonical roundtrip mismatch"
		);
	}
	let (n,e,m):(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM edda_galaxy_v1.system_index),(SELECT count(*) FROM edda_galaxy_v1.directory_evidence),(SELECT count(*) FROM edda_galaxy_v1.membership)").fetch_one(db).await?;
	ensure!(
		n == i64::try_from(expected.len()).expect("bounded fixture value") && e == n && m == 0,
		"cardinality/membership mismatch"
	);
	Ok(())
}
async fn query_sets(db: &mut PgConnection) -> Result<Vec<BTreeSet<SystemKey>>> {
	let mut sets = Vec::new();
	for name in ["Cost Ω", "cost CLOCKS", "shared name", "Generated 0 "] {
		let rows: Vec<(String, String)> = sqlx::query_as(
			"SELECT world::text,address::text FROM edda_galaxy_v1.system_index WHERE lower(name)=lower($1)",
		)
		.bind(name)
		.fetch_all(&mut *db)
		.await?;
		sets.push(
			rows.into_iter()
				.map(|(w, a)| key(&w, &a))
				.collect::<Result<_>>()?,
		);
	}
	for radius in [0., 0.000_976_562_5, 1024., 16384., 100_000.] {
		for exact in [false, true] {
			let sql = format!(
				"SELECT world::text,address::text FROM edda_galaxy_v1.system_index WHERE public.cube_enlarge(public.cube(ARRAY[x,y,z]),0.0009765625,3) && public.cube(ARRAY[-$1::float8,-$1::float8,-$1::float8],ARRAY[$1::float8,$1::float8,$1::float8]) {}",
				if exact {
					"AND x*x+y*y+z*z <= $1*$1"
				} else {
					""
				}
			);
			let rows: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
				.bind(radius)
				.fetch_all(&mut *db)
				.await?;
			sets.push(
				rows.into_iter()
					.map(|(w, a)| key(&w, &a))
					.collect::<Result<_>>()?,
			);
		}
	}
	Ok(sets)
}
fn millis(t: Instant) -> f64 {
	t.elapsed().as_secs_f64() * 1000.
}
#[derive(Default)]
struct Recorder {
	last: BTreeMap<String, Value>,
	last_lengths: BTreeMap<String, Value>,
	frames: Vec<Value>,
	names: Vec<String>,
}
impl Recorder {
	fn encoded_names(&self) -> Value {
		json!(
			self.names
				.iter()
				.map(|name| {
					for (code, prefix) in [
						"edda_galaxy_v1.",
						"edda_market.",
						"edda_cost.",
						"pg_toast.pg_toast_",
					]
					.iter()
					.enumerate()
					{
						if let Some(suffix) = name.strip_prefix(prefix) {
							return json!([code, suffix]);
						}
					}
					json!([-1, name])
				})
				.collect::<Vec<_>>()
		)
	}
	fn label(&mut self, name: &str) -> usize {
		if let Some(i) = self.names.iter().position(|n| n == name) {
			i
		} else {
			let i = self.names.len();
			self.names.push(name.into());
			i
		}
	}
	#[expect(
		clippy::too_many_lines,
		reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
	)]
	async fn record(
		&mut self,
		db: &mut PgConnection,
		pg: &IsolatedPostgres,
		model: &str,
		phase: &str,
	) -> Result<()> {
		let scope: &[&str] = if ["scratch_controls", "logged", "unlogged"].contains(&model) {
			&["edda_cost"]
		} else {
			&["edda_galaxy_v1", "edda_market", "edda_cost"]
		};
		let snapshot = footprint::snapshot_scoped(db, pg, scope).await?;
		if phase == "migrated_empty" {
			let default = footprint::snapshot(db, pg).await?;
			ensure!(
				default["relation_allocated_blocks_bytes"]
					== snapshot["relation_allocated_blocks_bytes"],
				"migrated baseline default/scoped mismatch"
			);
		}
		let groups = snapshot["relation_allocated_blocks_bytes"]
			.as_object()
			.context("groups")?;
		let objects = snapshot["relation_file_allocated_blocks_bytes"]
			.as_object()
			.context("objects")?;
		let grouped: u64 = groups
			.values()
			.map(|v| {
				v.as_object()
					.unwrap()
					.values()
					.map(|n| n.as_u64().unwrap())
					.sum::<u64>()
			})
			.sum();
		ensure!(
			grouped
				== objects
					.values()
					.map(|o| o["allocated_blocks_bytes"].as_u64().unwrap())
					.sum::<u64>(),
			"objects partition grouped bytes"
		);
		let mut current = BTreeMap::new();
		for (name, o) in objects {
			let f = &o["fork_allocated_blocks_bytes"];
			ensure!(
				f.as_object()
					.unwrap()
					.values()
					.map(|n| n.as_u64().unwrap())
					.sum::<u64>()
					== o["allocated_blocks_bytes"].as_u64().unwrap(),
				"fork partition"
			);
			current.insert(
				name.clone(),
				json!([
					o["parent"],
					o["component"],
					o["allocated_blocks_bytes"],
					f["main"].as_u64().unwrap_or(0),
					f["fsm"].as_u64().unwrap_or(0),
					f["vm"].as_u64().unwrap_or(0),
					f["init"].as_u64().unwrap_or(0),
					f["other"].as_u64().unwrap_or(0)
				]),
			);
		}
		let mut changes = BTreeMap::new();
		for (k, v) in &current {
			if self.last.get(k) != Some(v) {
				changes.insert(k.clone(), v.clone());
			}
		}
		for k in self.last.keys() {
			if !current.contains_key(k) {
				changes.insert(k.clone(), Value::Null);
			}
		}
		self.last = current;
		let lengths: BTreeMap<String, Value> =
			serde_json::from_value(snapshot["pg_total_relation_fork_lengths"].clone())?;
		let mut length_changes = BTreeMap::new();
		for (k, v) in &lengths {
			if self.last_lengths.get(k) != Some(v) {
				length_changes.insert(k.clone(), v.clone());
			}
		}
		for k in self.last_lengths.keys() {
			if !lengths.contains_key(k) {
				length_changes.insert(k.clone(), Value::Null);
			}
		}
		self.last_lengths = lengths;
		let mut compact = Vec::new();
		for (name, value) in changes {
			let id = self.label(&name);
			if value.is_null() {
				compact.push(json!([id, null]));
			} else {
				let parent = self.label(value[0].as_str().context("file parent")?);
				let component = match value[1].as_str().context("component")? {
					"heap_and_forks" => 0,
					"indexes" => 1,
					"toast_heap_and_forks" => 2,
					"toast_indexes" => 3,
					_ => anyhow::bail!("file component"),
				};
				let mut row = vec![json!(id), json!(parent), json!(component)];
				row.extend(value.as_array().unwrap()[2..].iter().cloned());
				while row.len() > 3 && row.last() == Some(&json!(0)) {
					row.pop();
				}
				compact.push(Value::Array(row));
			}
		}
		let temporary: (i64, i64) = sqlx::query_as(
			"SELECT temp_files,temp_bytes FROM pg_stat_database WHERE datname=current_database()",
		)
		.fetch_one(&mut *db)
		.await?;
		let compact_lengths: Vec<_> = length_changes
			.into_iter()
			.map(|(name, value)| json!([self.label(&name), value]))
			.collect();
		self.frames.push(json!([
			model,
			phase,
			compact,
			grouped,
			compact_lengths,
			temporary,
			snapshot["cluster_allocated_bytes"],
			snapshot["cluster_logical_bytes"],
			snapshot["wal_allocated_files_bytes"],
			free_bytes(pg.root())?
		]));
		Ok(())
	}
}
fn free_bytes(root: &std::path::Path) -> Result<u64> {
	let output = std::process::Command::new("df")
		.arg("-k")
		.arg(root)
		.output()?;
	ensure!(output.status.success(), "fixture df failed");
	let text = std::str::from_utf8(&output.stdout)?;
	let available: u64 = text
		.lines()
		.last()
		.context("df line")?
		.split_whitespace()
		.nth(3)
		.context("df free")?
		.parse()?;
	Ok(available * 1024)
}
async fn wal(db: &mut PgConnection) -> Result<String> {
	Ok(
		sqlx::query_scalar("SELECT pg_current_wal_insert_lsn()::text")
			.fetch_one(db)
			.await?,
	)
}
async fn wal_delta(db: &mut PgConnection, before: &str) -> Result<String> {
	Ok(
		sqlx::query_scalar("SELECT pg_wal_lsn_diff(pg_current_wal_insert_lsn(),$1::pg_lsn)::text")
			.bind(before)
			.fetch_one(db)
			.await?,
	)
}
async fn logical(db: &mut PgConnection, model: Model) -> Result<Value> {
	let value:Value=sqlx::query_scalar("SELECT jsonb_build_object('rows',count(*),'known_clocks',count(base_observed_seconds),'timestamp_spellings',count(DISTINCT base_original_timestamp),'timestamp_text_bytes',coalesce(sum(octet_length(base_original_timestamp)),0),'digest_payload_bytes',coalesce(sum(octet_length(base_record_sha256)),0),'exceptions',count(*) FILTER(WHERE exceptions<>'{}'),'exception_text_bytes',coalesce(sum(octet_length(exceptions::text)),0),'coordinate_evidence',count(source_coordinates),'coordinate_text_bytes',coalesce(sum(octet_length(source_coordinates::text)),0),'evidence_row_pg_column_size',coalesce(sum(pg_column_size(e)),0),'timestamp_pg_column_size',coalesce(sum(pg_column_size(base_original_timestamp)),0),'digest_pg_column_size',coalesce(sum(pg_column_size(base_record_sha256)),0),'exception_pg_column_size',coalesce(sum(pg_column_size(exceptions)),0),'coordinate_pg_column_size',coalesce(sum(pg_column_size(source_coordinates)),0)) FROM edda_galaxy_v1.directory_evidence e").fetch_one(&mut *db).await?;
	let names:Value=sqlx::query_scalar("SELECT jsonb_build_object('directory_row_pg_column_size',coalesce(sum(pg_column_size(s)),0),'name_pg_column_size',coalesce(sum(pg_column_size(name)),0),'name_text_bytes',coalesce(sum(octet_length(name)),0),'world_pg_column_size',coalesce(sum(pg_column_size(world)),0),'address_pg_column_size',coalesce(sum(pg_column_size(address)),0),'xyz_pg_column_size',coalesce(sum(pg_column_size(x)+pg_column_size(y)+pg_column_size(z)),0)) FROM edda_galaxy_v1.system_index s").fetch_one(&mut *db).await?;
	let descriptors:Value=sqlx::query_scalar("SELECT jsonb_build_object('rows',count(*),'row_pg_column_size',coalesce(sum(pg_column_size(d)),0)) FROM edda_galaxy_v1.source_descriptor d").fetch_one(&mut *db).await?;
	let physical: (i64,i64,i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT coalesce(sum(pg_column_size(t)),0)::bigint,coalesce(sum(pg_column_size(world)),0)::bigint,coalesce(sum(pg_column_size(address)),0)::bigint FROM {} t",model.table()))).fetch_one(&mut *db).await?;
	Ok(
		json!({"view_evidence":value,"view_directory":names,"descriptors":descriptors,"physical_row_world_address_pg_sizes":physical,"logical_not_physical_attribution":true}),
	)
}
async fn constraints(db: &mut PgConnection, model: Model) -> Result<()> {
	let w = if model == Model::Compact {
		"7"
	} else {
		"'unsupported'"
	};
	let cases = [
		(
			format!(
				"INSERT INTO {} SELECT * FROM {} LIMIT 1",
				model.table(),
				model.table()
			),
			"23505",
		),
		(format!("UPDATE {} SET world={w}", model.table()), "23514"),
		(
			format!("UPDATE {} SET address=NULL", model.table()),
			"23502",
		),
		(
			format!(
				"UPDATE {} SET base_record_sha256=decode(repeat('ab',31),'hex')",
				model.evidence()
			),
			"23514",
		),
		(
			format!("UPDATE {} SET base_source=-1", model.evidence()),
			"23503",
		),
	];
	for (sql, code) in cases {
		let mut tx = db.begin().await?;
		let error = sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
			.execute(&mut *tx)
			.await
			.expect_err("invalid physical row accepted");
		ensure!(
			error
				.as_database_error()
				.and_then(sqlx::error::DatabaseError::code)
				.as_deref()
				== Some(code),
			"unexpected physical constraint"
		);
		tx.rollback().await?;
	}
	if model != Model::Fused {
		let target = model.evidence();
		let address = if model == Model::Compact {
			"987654321"
		} else {
			"'987654321'"
		};
		let mut tx = db.begin().await?;
		let error = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"UPDATE {target} SET address={address} WHERE ctid=(SELECT ctid FROM {target} LIMIT 1)"
		)))
		.execute(&mut *tx)
		.await
		.expect_err("orphan evidence accepted");
		ensure!(
			error
				.as_database_error()
				.and_then(sqlx::error::DatabaseError::code)
				.as_deref()
				== Some("23503"),
			"evidence FK mismatch"
		);
		tx.rollback().await?;
	}
	Ok(())
}
async fn index_shapes(db: &mut PgConnection, model: Model) -> Result<Value> {
	let rows:Vec<(String,String,bool,bool,String)>=sqlx::query_as("SELECT c.relname,a.amname,i.indisvalid,i.indisready,pg_get_indexdef(c.oid) FROM pg_index i JOIN pg_class c ON c.oid=i.indexrelid JOIN pg_am a ON a.oid=c.relam WHERE i.indrelid=$1::regclass OR i.indrelid=$2::regclass ORDER BY c.relname").bind(model.table()).bind(model.evidence()).fetch_all(db).await?;
	ensure!(rows.iter().all(|r| r.2 && r.3), "invalid/unready index");
	Ok(json!(rows))
}
async fn transition_proofs(
	database: &IsolatedDatabase,
	db: &mut PgConnection,
	pg: &IsolatedPostgres,
	model: Model,
	rows: &[Pair],
	old: &BTreeMap<SystemKey, Pair>,
	recorder: &mut Recorder,
) -> Result<Value> {
	let before = wal(db).await?;
	let mut tx = db.begin().await?;
	write(&mut tx, model, rows).await?;
	let mut observer = database.connect().await?;
	check(&mut observer, old).await?;
	tx.rollback().await?;
	check(db, old).await?;
	recorder
		.record(db, pg, model.name(), "after_outer_rollback")
		.await?;
	let (ready, wait) = tokio::sync::oneshot::channel();
	let owned = database.connect().await?;
	let rows = rows.to_vec();
	let task = tokio::spawn(async move {
		let mut owned = owned;
		let mut tx = owned.begin().await?;
		write(&mut tx, model, &rows).await?;
		let _ = ready.send(());
		std::future::pending::<()>().await;
		Ok::<_, anyhow::Error>(())
	});
	wait.await?;
	check(&mut observer, old).await?;
	task.abort();
	ensure!(task.await.unwrap_err().is_cancelled(), "task not cancelled");
	// This owned session's lock waits for the cancelled writer to finish rollback.
	let mut fence = db.begin().await?;
	sqlx::query(sqlx::AssertSqlSafe(format!(
		"LOCK TABLE {} IN SHARE ROW EXCLUSIVE MODE",
		model.table()
	)))
	.execute(&mut *fence)
	.await?;
	fence.commit().await?;
	check(db, old).await?;
	recorder
		.record(db, pg, model.name(), "after_task_cancellation")
		.await?;
	Ok(
		json!({"outer_rollback":true,"task_cancellation":true,"uncommitted_old_reader":true,"generated_wal_bytes":wal_delta(db,&before).await?,"allocation_after_rollback_retained":true}),
	)
}
fn logical_columns(value: &Value, prefix: &str, result: &mut BTreeMap<String, Value>) {
	if let Some(object) = value.as_object() {
		for (key, value) in object {
			logical_columns(value, &format!("{prefix}/{key}"), result);
		}
	} else {
		result.insert(prefix.into(), value.clone());
	}
}
#[expect(
	clippy::too_many_lines,
	reason = "one fixture keeps the ordered setup, transitions and postconditions visible together"
)]
async fn layout_proof(pg: &IsolatedPostgres, monitor: &footprint::Monitor) -> Result<Value> {
	let input = inputs()?;
	let mut recorder = Recorder::default();
	let mut models = Vec::new();
	let mut reference_queries = Vec::new();
	let mut columns: Vec<String> = Vec::new();
	for model in [Model::Reference, Model::Compact, Model::Fused] {
		monitor.check()?;
		let database = pg.create_database().await?;
		let mut db = database.connect().await?;
		sqlx::raw_sql("SET log_min_messages='panic';SET log_min_error_statement='panic';SET log_error_verbosity='terse'").execute(&mut db).await?;
		migrate_tiered(&mut db).await?;
		audit_tiered(&mut db).await?;
		recorder
			.record(&mut db, pg, model.name(), "migrated_empty")
			.await?;
		install(&mut db, model).await?;
		recorder
			.record(&mut db, pg, model.name(), "model_empty")
			.await?;
		let indexes = index_shapes(&mut db, model).await?;
		let mut expected = BTreeMap::new();
		let mut stages = Vec::new();
		let mut previous = 0;
		for target in [100, 900, 1000] {
			monitor.reset_phase();
			let mut transitions = Value::Null;
			if target == 1000 {
				transitions = transition_proofs(
					&database,
					&mut db,
					pg,
					model,
					&input.pairs[900..],
					&expected,
					&mut recorder,
				)
				.await?;
			}
			let lsn = wal(&mut db).await?;
			let mut old_reader = database.connect().await?;
			let mut snapshot = old_reader.begin().await?;
			sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
				.execute(&mut *snapshot)
				.await?;
			check(&mut snapshot, &expected).await?;
			let transaction = Instant::now();
			let t = Instant::now();
			let mut tx = db.begin().await?;
			let begin_ms = millis(t);
			let t = Instant::now();
			write(&mut tx, model, &input.pairs[previous..target]).await?;
			let write_ms = millis(t);
			let mut observer = database.connect().await?;
			check(&mut observer, &expected).await?;
			let t = Instant::now();
			tx.commit().await?;
			let commit_ms = millis(t);
			let transaction_ms = millis(transaction);
			check(&mut snapshot, &expected).await?;
			snapshot.rollback().await?;
			fold(&mut expected, &input.pairs[previous..target])?;
			ensure!(
				expected.len() == if target == 100 { 97 } else { 897 },
				"frozen identity cardinality"
			);
			let t = Instant::now();
			check(&mut db, &expected).await?;
			let read_ms = millis(t);
			let sets = query_sets(&mut db).await?;
			if model == Model::Reference {
				reference_queries.push(sets.clone());
			} else {
				ensure!(
					sets == reference_queries[stages.len()],
					"native query candidate/exact set mismatch"
				);
			}
			recorder
				.record(&mut db, pg, model.name(), &format!("committed_{target}"))
				.await?;
			let mut fields = BTreeMap::new();
			logical_columns(&logical(&mut db, model).await?, "", &mut fields);
			let labels: Vec<_> = fields.keys().cloned().collect();
			if columns.is_empty() {
				columns = labels;
			} else {
				ensure!(columns == labels, "logical diagnostic column schema");
			}
			stages.push(json!({"records":target,"sampled_phase_peak":monitor.phase_peak(),"identities":expected.len(),"repeated":target-expected.len(),"canonical_truth_sha256":semantic_hash(&expected.values().collect::<Vec<_>>())?,"query_sets_sha256":semantic_hash(&sets)?,"logical_values":fields.values().collect::<Vec<_>>(),"timings_ms":[begin_ms,write_ms,commit_ms,transaction_ms,read_ms],"generated_wal_bytes":wal_delta(&mut db,&lsn).await?,"transition_proofs":transitions}));
			previous = target;
		}
		constraints(&mut db, model).await?;
		check(&mut db, &expected).await?;
		recorder
			.record(
				&mut db,
				pg,
				model.name(),
				"after_constraint_refusal_rollbacks",
			)
			.await?;
		models.push(json!({"model":model.name(),"runtime_audit_supported":model==Model::Reference,"indexes":indexes,"stages":stages}));
	}
	Ok(
		json!({"proof":"independent_directory_layouts","raw_input_bytes":input.raw_bytes,"typed_input_bytes":input.typed_bytes,"initial_stream_sha256":input.initial_hash,"churn_stream_sha256":input.churn_hash,"logical_columns":columns,"models":models,"file_name_prefixes":["edda_galaxy_v1.","edda_market.","edda_cost.","pg_toast.pg_toast_"],"file_names":recorder.encoded_names(),"frame_columns":["model","phase","file_changes","grouped_total","sql_length_changes","temp_counter_files_bytes","cluster_allocated","cluster_logical","wal_files","free_bytes"],"allocation_frames":recorder.frames,"frame_encoding":"file_changes replace prior-frame objects by name; null removes; state continues across model databases, not physical reclamation; object arrays=[object_id,parent_id,component_code,total,main,fsm,vm,init,other]; names use prefix-coded file_names, -1 means literal; omitted numeric tails are zero; components 0=heap/forks,1=indexes,2=TOAST heap/forks,3=TOAST indexes; grouped bytes are derived from the SAME objects, never added","timing_columns":["begin","write_api_or_experimental_sql","commit","transaction_wall_including_observer_barrier","readback"],"timing_limit":"experimental row SQL and reference bulk differ; not a throughput comparison","limits":["no source/report/private input, generated vectors only","old renamed empty tables and descriptor/market/scratch overhead remain accounted","logical view sizes are not physical per-column byte attribution","no sum of independent savings, forecast, fit, reindex/vacuum or physical reclamation","normal shape audit refuses alternatives; views are fixture-only, no writer/activation contract","monitors start after startup; sampling not absolute quota/peak"]}),
	)
}
async fn seen_proof(pg: &IsolatedPostgres, monitor: &footprint::Monitor) -> Result<Value> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_tiered(&mut db).await?;
	let overhead = footprint::snapshot(&mut db, pg).await?;
	sqlx::raw_sql("CREATE SCHEMA edda_cost;REVOKE ALL ON SCHEMA edda_cost FROM PUBLIC;CREATE TABLE edda_cost.seen_logged(LIKE edda_galaxy_v1.import_seen INCLUDING ALL);CREATE UNLOGGED TABLE edda_cost.seen_unlogged(LIKE edda_galaxy_v1.import_seen INCLUDING ALL);CREATE TABLE edda_cost.lease_logged(LIKE edda_galaxy_v1.import_seen_lease INCLUDING ALL);CREATE UNLOGGED TABLE edda_cost.lease_unlogged(LIKE edda_galaxy_v1.import_seen_lease INCLUDING ALL);REVOKE ALL ON ALL TABLES IN SCHEMA edda_cost FROM PUBLIC;").execute(&mut db).await?;
	let mut recorder = Recorder::default();
	recorder
		.record(&mut db, pg, "scratch_controls", "empty")
		.await?;
	let mut phases = Vec::new();
	let ids: Vec<_> = (0..1000)
		.map(|i| {
			address_bits(SystemAddress::new(if i < 4 {
				[0, u64::MAX, i64::MAX as u64, 1u64 << 63][i]
			} else {
				i as u64
			}))
		})
		.collect();
	ensure!(
		serde_json::to_vec(&ids)?.len() * 2 <= 2 * 1024 * 1024,
		"scratch bounds"
	);
	for name in ["logged", "unlogged"] {
		monitor.reset_phase();
		let lsn = wal(&mut db).await?;
		let mut tx = db.begin().await?;
		sqlx::query(sqlx::AssertSqlSafe(format!("INSERT INTO edda_cost.seen_{name}(address_bits,first_ordinal,first_selected_ordinal,index_committed,details_committed) SELECT id,ordinal,CASE WHEN ordinal%2=0 THEN ordinal ELSE NULL END,true,ordinal%2=0 FROM unnest($1::bigint[]) WITH ORDINALITY s(id,ordinal)"))).bind(&ids).execute(&mut *tx).await?;
		sqlx::query(sqlx::AssertSqlSafe(format!(
			"INSERT INTO edda_cost.lease_{name} VALUES(true,decode(repeat('ab',32),'hex'),'live')"
		)))
		.execute(&mut *tx)
		.await?;
		tx.commit().await?;
		let rows: Vec<(i64, i64, Option<i64>, bool, bool)> = sqlx::query_as(sqlx::AssertSqlSafe(
			format!("SELECT * FROM edda_cost.seen_{name} ORDER BY first_ordinal"),
		))
		.fetch_all(&mut db)
		.await?;
		ensure!(rows.len() == 1000, "scratch rows");
		for (i, row) in rows.iter().enumerate() {
			let n = i64::try_from(i).expect("bounded fixture value") + 1;
			ensure!(
				row.0 == ids[i]
					&& row.1 == n
					&& row.2 == if n % 2 == 0 { Some(n) } else { None }
					&& row.3
					&& row.4 == (n % 2 == 0),
				"scratch readback"
			);
		}
		let mut bad = db.begin().await?;
		ensure!(
			sqlx::query(sqlx::AssertSqlSafe(format!(
				"UPDATE edda_cost.seen_{name} SET index_committed=false WHERE details_committed"
			)))
			.execute(&mut *bad)
			.await
			.is_err(),
			"scratch check"
		);
		bad.rollback().await?;
		recorder.record(&mut db, pg, name, "populated").await?;
		let flags:Vec<(String,String)>=sqlx::query_as("SELECT relname,relpersistence::text FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_cost' AND relkind='r' ORDER BY relname").fetch_all(&mut db).await?;
		ensure!(
			flags
				.iter()
				.all(|(n, p)| p == if n.ends_with("unlogged") { "u" } else { "p" }),
			"persistence mismatch"
		);
		phases.push(json!({"model":name,"rows":rows.len(),"sampled_phase_peak":monitor.phase_peak(),"generated_wal_bytes":wal_delta(&mut db,&lsn).await?,"persistence":flags}));
	}
	let after = footprint::snapshot(&mut db, pg).await?;
	ensure!(
		after["relation_allocated_blocks_bytes"] == overhead["relation_allocated_blocks_bytes"],
		"control changed other physical relations"
	);
	Ok(
		json!({"proof":"seen_logged_unlogged_control","unchanged_other_fixture_relations":overhead["relation_allocated_blocks_bytes"],"phases":phases,"file_name_prefixes":["edda_galaxy_v1.","edda_market.","edda_cost.","pg_toast.pg_toast_"],"file_names":recorder.encoded_names(),"frame_columns":["model","phase","file_changes","grouped_total","sql_length_changes","temp_counter_files_bytes","cluster_allocated","cluster_logical","wal_files","free_bytes"],"allocation_frames":recorder.frames,"frame_encoding":"file_changes replace prior object; arrays=[object_id,parent_id,component_code,total,main,fsm,vm,init,other]; prefix-coded file_names, -1 means literal; omitted numeric tails are zero; components 0=heap/forks,1=indexes,2=TOAST heap/forks,3=TOAST indexes; same allocation as grouped totals, not additive","limitations":"not a third directory model; lost UNLOGGED scratch still requires rebuild from durable run/source authority; no new source run; no crash recovery claim"}),
	)
}
async fn bounded(layouts: bool) -> Result<()> {
	tokio::time::timeout(Duration::from_secs(240),async {
		let mut pg=IsolatedPostgres::start().await?;let root=pg.root().to_path_buf();
		let monitor=footprint::Monitor::start(root.clone(),pg.data_dir().join("pg_wal"));
		let result=tokio::select!{r=async {if layouts {layout_proof(&pg,&monitor).await} else {seen_proof(&pg,&monitor).await}}=>r,()=monitor.violation()=>Err(anyhow::anyhow!("owned physical proof bound"))};
		let check=monitor.check();let sampled=monitor.summary();drop(monitor);let stopped=pg.stop().await;drop(pg);
		ensure!(!root.exists(),"owned fixture cleanup incomplete");stopped?;check?;
		let value=json!({"result":result?,"sampled":sampled,"owned_cleanup_confirmed":true});
		let bytes=serde_json::to_vec(&value)?;ensure!(bytes.len()<=if layouts {26*1024} else {9*1024},"bounded evidence allocation refused: {} bytes",bytes.len());
		println!("{}",std::str::from_utf8(&bytes)?);Ok::<_,anyhow::Error>(())
	}).await.context("240s owned physical proof timeout")??;
	Ok(())
}
#[tokio::test]
#[ignore = "owned synthetic physical layouts only; 256MiB/240s"]
async fn directory_layouts_preserve_facts_and_measure_cost() -> Result<()> {
	bounded(true).await
}
#[tokio::test]
#[ignore = "owned logged/UNLOGGED scratch control only; 256MiB/240s"]
async fn seen_persistence_control_measures_all_forks() -> Result<()> {
	bounded(false).await
}

#[path = "physical_header_support.rs"]
mod physical_header_support;

#[path = "physical_header_cost_tests.rs"]
mod physical_header_cost_tests;

#[path = "physical_lookup_plan_tests.rs"]
mod physical_lookup_plan_tests;
