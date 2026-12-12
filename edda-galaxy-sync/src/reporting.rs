use crate::{
	Progress,
	coverage::{self, Continuation, Detail, GridSpec, Tallies},
};
use anyhow::{Context, Result};
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use std::{
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::{Duration, Instant},
};

const PROGRESS_INTERVAL: Duration = Duration::from_secs(60);
const SNAPSHOT_INTERVAL: Duration = Duration::from_secs(600);
const WRITE_DEADLINE: Duration = Duration::from_secs(2);

#[derive(Clone, Default)]
pub struct Config {
	pub database_volume_path: Option<PathBuf>,
	pub coverage_detail: Option<Detail>,
	missing: Arc<AtomicBool>,
}
impl Config {
	pub fn new(database_volume_path: Option<PathBuf>, coverage_detail: Option<Detail>) -> Self {
		Self {
			database_volume_path,
			coverage_detail,
			..Self::default()
		}
	}
}

struct Cadence {
	progress: Option<Instant>,
	snapshot: Instant,
}
impl Cadence {
	fn progress_due(&mut self, now: Instant, force: bool) -> bool {
		if force
			|| self
				.progress
				.is_none_or(|last| now.duration_since(last) >= PROGRESS_INTERVAL)
		{
			self.progress = Some(now);
			true
		} else {
			false
		}
	}
	fn snapshot_due(&mut self, now: Instant, complete: bool) -> bool {
		if complete || now.duration_since(self.snapshot) >= SNAPSHOT_INTERVAL {
			self.snapshot = now;
			true
		} else {
			false
		}
	}
}

struct ImportKey {
	root: String,
	scope_hash: String,
	source: String,
}

impl ImportKey {
	async fn lock(&self, db: &mut PgConnection) -> Result<()> {
		sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(jsonb_build_array($1::text,$2::text,$3::text)::text, 42))")
			.bind(&self.root).bind(&self.scope_hash).bind(&self.source)
			.execute(db).await?;
		Ok(())
	}
}

pub struct Import {
	key: ImportKey,
	config: Config,
	total: u64,
	db: Option<PgConnection>,
	cadence: Cadence,
	tallies: Option<Tallies>,
	warned: bool,
}

impl Import {
	pub async fn open(
		root: &Path,
		url: &Option<String>,
		config: Config,
		source: String,
		total: u64,
		detail: Option<GridSpec>,
		p: &Progress,
	) -> Self {
		let mut import = Self {
			key: ImportKey {
				root: String::new(),
				scope_hash: p.scope_hash.clone(),
				source,
			},
			config,
			total,
			db: None,
			cadence: Cadence {
				progress: None,
				snapshot: Instant::now(),
			},
			tallies: None,
			warned: false,
		};
		if import.config.missing.load(Ordering::Relaxed) {
			return import;
		}
		match tokio::time::timeout(WRITE_DEADLINE, async {
			let root = root.canonicalize()?;
			let root = root
				.to_str()
				.context("invalid sync root encoding")?
				.to_owned();
			let db = crate::db(url).await?;
			Ok::<_, anyhow::Error>((root, db))
		})
		.await
		{
			Ok(Ok((root, db))) => {
				import.key.root = root;
				import.db = Some(db);
			}
			_ => {
				import.warn("connection or canonical root unavailable");
				return import;
			}
		}
		if p.ordinal != 0 {
			let resume = tokio::time::timeout(WRITE_DEADLINE, import.resume(p.ordinal)).await;
			match resume {
				Ok(Ok(tallies)) => import.tallies = tallies,
				Ok(Err(err)) => import.failed(&err),
				Err(_) => import.timed_out(),
			}
		}
		if import.db.is_some() && import.tallies.is_none() {
			let mut tallies = Tallies::new(detail);
			tallies.resumed_gap_ordinals = p.ordinal;
			import.tallies = Some(tallies);
		}
		import
	}

	async fn resume(&mut self, ordinal: u64) -> Result<Option<Tallies>> {
		let db = self.db.as_mut().context("missing reporting connection")?;
		let mut tx = db.begin().await?;
		short_timeout(&mut tx).await?;
		// A prior traversal of the source can have a checkpoint ahead of this
		// one (e.g. archive replay or recovery from a local backup).
		let saved: Option<(i64, Value, sqlx::types::Json<Continuation>)> = sqlx::query_as(
			"SELECT s.ordinal, s.data, c.data
			FROM edda_galaxy.coverage_snapshot s
			JOIN edda_galaxy.coverage_import_categories c ON c.snapshot_id=s.id
			WHERE s.kind='import' AND s.root=$1 AND s.scope_hash=$2 AND s.source=$3 AND s.ordinal <= $4
			ORDER BY s.observed_at DESC, s.id DESC LIMIT 1",
		)
		.bind(&self.key.root)
		.bind(&self.key.scope_hash)
		.bind(&self.key.source)
		.bind(i64::try_from(ordinal)?)
		.fetch_optional(&mut *tx)
		.await?;
		tx.commit().await?;
		if let Some((saved, data, categories)) = saved {
			let mut tallies = Tallies::restore(&data, categories.0)?;
			tallies.resumed_gap_ordinals += ordinal - u64::try_from(saved)?;
			Ok(Some(tallies))
		} else {
			Ok(None)
		}
	}

	pub fn spansh(&mut self, values: &[Value]) {
		if let Some(tallies) = &mut self.tallies {
			for value in values {
				tallies.spansh(value);
			}
		}
	}
	pub fn archive(&mut self, record: &Value) {
		if let Some(tallies) = &mut self.tallies {
			tallies.archive(record);
		}
	}

	pub async fn publish(&mut self, p: &Progress, position: Option<u64>, stopping: bool) {
		if self.db.is_none() {
			return;
		}
		let now = Instant::now();
		if self.cadence.progress_due(now, stopping || p.complete) {
			let result =
				tokio::time::timeout(WRITE_DEADLINE, self.progress(p, position, stopping)).await;
			match result {
				Ok(Ok(())) => {}
				Ok(Err(err)) => self.failed(&err),
				Err(_) => self.timed_out(),
			}
		}
		if self.db.is_some() && self.cadence.snapshot_due(now, p.complete) {
			let result = tokio::time::timeout(WRITE_DEADLINE, self.snapshot(p)).await;
			match result {
				Ok(Ok(())) => {}
				Ok(Err(err)) => self.failed(&err),
				Err(_) => self.timed_out(),
			}
		}
	}

	async fn progress(
		&mut self,
		p: &Progress,
		position: Option<u64>,
		stopping: bool,
	) -> Result<()> {
		let root_path = Path::new(&self.key.root);
		let (root_free, root_total) = disk(Some(root_path));
		let (volume_free, volume_total) = disk(self.config.database_volume_path.as_deref());
		let db = self.db.as_mut().context("missing reporting connection")?;
		let mut tx = db.begin().await?;
		short_timeout(&mut tx).await?;
		self.key.lock(&mut tx).await?;
		sqlx::query(
			"INSERT INTO edda_galaxy.import_progress (
				root, scope_hash, source, observed_at, ordinal, selected, outside, deferred,
				complete, skipped_future_patches, source_position, source_total, root_free_bytes,
				root_total_bytes, database_volume_free_bytes, database_volume_total_bytes, database_bytes
			)
			SELECT $1,$2,$3,clock_timestamp(),$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,
				pg_database_size(current_database())
			WHERE $16 OR NOT EXISTS (
				SELECT FROM edda_galaxy.import_progress
				WHERE root=$1 AND scope_hash=$2 AND source=$3 AND observed_at > now() - interval '60 seconds'
			)
			ON CONFLICT DO NOTHING",
		)
		.bind(&self.key.root)
		.bind(&self.key.scope_hash)
		.bind(&self.key.source)
		.bind(i64::try_from(p.ordinal)?)
		.bind(i64::try_from(p.selected)?)
		.bind(i64::try_from(p.outside)?)
		.bind(i64::try_from(p.deferred)?)
		.bind(p.complete)
		.bind(i64::try_from(p.skipped_future_patches)?)
		.bind(position.and_then(|n| i64::try_from(n).ok()))
		.bind(i64::try_from(self.total).ok())
		.bind(root_free)
		.bind(root_total)
		.bind(volume_free)
		.bind(volume_total)
		.bind(stopping || p.complete)
		.execute(&mut *tx)
		.await?;
		tx.commit().await?;
		Ok(())
	}

	async fn snapshot(&mut self, p: &Progress) -> Result<()> {
		let Some(tallies) = &self.tallies else {
			return Ok(());
		};
		let (data, categories) = tallies.snapshot();
		let db = self.db.as_mut().context("missing reporting connection")?;
		let mut tx = db.begin().await?;
		short_timeout(&mut tx).await?;
		self.key.lock(&mut tx).await?;
		let id: i64 = sqlx::query_scalar(
			"INSERT INTO edda_galaxy.coverage_snapshot
				(kind,root,scope_hash,source,ordinal,observed_at,complete,data)
			VALUES ('import',$1,$2,$3,$4,clock_timestamp(),$5,$6)
			RETURNING id",
		)
		.bind(&self.key.root)
		.bind(&self.key.scope_hash)
		.bind(&self.key.source)
		.bind(i64::try_from(p.ordinal)?)
		.bind(p.complete)
		.bind(data)
		.fetch_one(&mut *tx)
		.await?;
		sqlx::query("INSERT INTO edda_galaxy.coverage_import_categories VALUES ($1,$2)")
			.bind(id)
			.bind(sqlx::types::Json(categories))
			.execute(&mut *tx)
			.await?;
		prune(&mut tx, Some(&self.key)).await?;
		tx.commit().await?;
		Ok(())
	}

	fn warn(&mut self, reason: &str) {
		if !self.warned {
			eprintln!("warning: galaxy import telemetry: {reason}");
			self.warned = true;
		}
	}
	fn failed(&mut self, err: &anyhow::Error) {
		if err
			.downcast_ref::<sqlx::Error>()
			.and_then(sqlx::Error::as_database_error)
			.and_then(sqlx::error::DatabaseError::code)
			.is_some_and(|code| code == "42P01")
		{
			if !self.config.missing.swap(true, Ordering::Relaxed) {
				eprintln!(
					"warning: galaxy import telemetry: tables missing; run migrate before the next import"
				);
			}
			self.db = None;
			self.tallies = None;
		} else {
			self.warn("publication or restore failed");
		}
	}
	fn timed_out(&mut self) {
		self.warn("database deadline exceeded; disabled for this import");
		// A cancelled query can leave protocol work queued on this connection.
		self.db = None;
		self.tallies = None;
	}
}

fn disk(path: Option<&Path>) -> (Option<i64>, Option<i64>) {
	let Some(stats) = path.and_then(|p| fs2::statvfs(p).ok()) else {
		return (None, None);
	};
	(
		i64::try_from(stats.available_space()).ok(),
		i64::try_from(stats.total_space()).ok(),
	)
}

async fn short_timeout(db: &mut PgConnection) -> Result<()> {
	sqlx::query("SET LOCAL statement_timeout = '1s'")
		.execute(db)
		.await?;
	Ok(())
}

async fn prune(db: &mut PgConnection, import: Option<&ImportKey>) -> Result<()> {
	sqlx::query(
		"DELETE FROM edda_galaxy.coverage_snapshot WHERE id IN (
			SELECT id FROM edda_galaxy.coverage_snapshot
			WHERE kind=$1 AND root IS NOT DISTINCT FROM $2
				AND scope_hash IS NOT DISTINCT FROM $3 AND source IS NOT DISTINCT FROM $4
			ORDER BY observed_at DESC, id DESC OFFSET 3
		)",
	)
	.bind(if import.is_some() { "import" } else { "store" })
	.bind(import.map(|k| &k.root))
	.bind(import.map(|k| &k.scope_hash))
	.bind(import.map(|k| &k.source))
	.execute(db)
	.await?;
	Ok(())
}

pub async fn rescan(
	db: &mut PgConnection,
	detail: Option<GridSpec>,
	timeout_seconds: u64,
) -> Result<i64> {
	anyhow::ensure!(
		(1..=86_400).contains(&timeout_seconds),
		"scan timeout must be 1..86400 seconds"
	);
	let mut read = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
		.execute(&mut *read)
		.await?;
	sqlx::query("SELECT set_config('statement_timeout',$1,true)")
		.bind(format!("{timeout_seconds}s"))
		.execute(&mut *read)
		.await?;
	let (observed_at, data): (String, Value) = sqlx::query_as(include_str!("coverage.sql"))
		.bind(serde_json::to_value(coverage::GALAXY)?)
		.bind(detail.map(serde_json::to_value).transpose()?)
		.bind(detail.and_then(|d| d.max.map(|[x, _]| x)))
		.bind(detail.and_then(|d| d.max.map(|[_, z]| z)))
		.fetch_one(&mut *read)
		.await?;
	read.commit().await?;

	let mut write = db.begin().await?;
	short_timeout(&mut write).await?;
	sqlx::query("SELECT pg_advisory_xact_lock(3671360042)")
		.execute(&mut *write)
		.await?;
	let id = sqlx::query_scalar(
		"INSERT INTO edda_galaxy.coverage_snapshot(kind,observed_at,complete,data)
		VALUES ('store',$1::text::timestamptz,true,$2) RETURNING id",
	)
	.bind(observed_at)
	.bind(data)
	.fetch_one(&mut *write)
	.await?;
	prune(&mut write, None).await?;
	write.commit().await?;
	Ok(id)
}

#[cfg(test)]
mod tests {
	use super::*;
	use edda_test_support::TestDatabase;
	use serde_json::json;

	#[test]
	fn coverage_reporting_cadence_and_forced_publication() {
		let start = Instant::now();
		let mut cadence = Cadence {
			progress: None,
			snapshot: start,
		};
		assert!(cadence.progress_due(start, false));
		assert!(!cadence.progress_due(start + Duration::from_secs(59), false));
		assert!(cadence.progress_due(start + Duration::from_secs(60), false));
		assert!(cadence.progress_due(start + Duration::from_secs(61), true));
		assert!(!cadence.snapshot_due(start + Duration::from_secs(599), false));
		assert!(cadence.snapshot_due(start + Duration::from_secs(600), false));
		assert!(cadence.snapshot_due(start + Duration::from_secs(601), true));
	}

	async fn fixture(database: &TestDatabase, root: &Path) -> Result<Import> {
		Ok(Import {
			key: ImportKey {
				root: root
					.canonicalize()?
					.to_str()
					.context("fixture root")?
					.to_owned(),
				scope_hash: "box".into(),
				source: "synthetic".into(),
			},
			config: Config::default(),
			total: 100,
			db: Some(database.connect().await?),
			cadence: Cadence {
				progress: None,
				snapshot: Instant::now(),
			},
			tallies: Some(Tallies::new(None)),
			warned: false,
		})
	}

	#[tokio::test]
	#[ignore = "requires a disposable PostgreSQL test database"]
	async fn coverage_reporting_postgres_import_progress_and_retention() -> Result<()> {
		let database = TestDatabase::create().await?;
		let mut db = database.connect().await?;
		edda_galaxy::migrate(&mut db).await?;
		edda_galaxy::migrate(&mut db).await?;
		let versions: Vec<i32> =
			sqlx::query_scalar("SELECT version FROM edda_galaxy.migration ORDER BY version")
				.fetch_all(&mut db)
				.await?;
		assert_eq!(versions, [36, 42]);
		edda_galaxy::migrate_online(&mut db).await?;
		// Recreate the shape of an existing installation with both online indexes.
		sqlx::raw_sql(
			"DROP TABLE edda_galaxy.coverage_import_categories, edda_galaxy.coverage_snapshot, edda_galaxy.import_progress;
			DELETE FROM edda_galaxy.migration WHERE version=42",
		).execute(&mut db).await?;
		edda_galaxy::migrate(&mut db).await?;
		let versions: Vec<i32> =
			sqlx::query_scalar("SELECT version FROM edda_galaxy.migration ORDER BY version")
				.fetch_all(&mut db)
				.await?;
		assert_eq!(versions, [36, 37, 38, 42]);

		let root = tempfile::tempdir()?;
		let mut import = fixture(&database, root.path()).await?;
		let mut p = Progress {
			ordinal: 10,
			selected: 7,
			outside: 2,
			deferred: 1,
			skipped_future_patches: 3,
			..Progress::default()
		};
		import.publish(&p, Some(20), false).await;
		import.publish(&p, Some(21), false).await;
		// Throttle is durable across separate writers and forced at clean stop.
		import.cadence.progress = None;
		import.publish(&p, Some(21), false).await;
		import.publish(&p, Some(22), true).await;
		p.complete = true;
		import.publish(&p, Some(100), false).await;
		let rows: Vec<Value> = sqlx::query_scalar(
			"SELECT to_jsonb(p) FROM edda_galaxy.import_progress p ORDER BY observed_at",
		)
		.fetch_all(&mut db)
		.await?;
		assert_eq!(rows.len(), 3);
		assert_eq!(rows[0]["root"], import.key.root);
		assert_eq!(rows[0]["scope_hash"], "box");
		assert_eq!(rows[0]["source"], "synthetic");
		assert_eq!(rows[0]["ordinal"], 10);
		assert_eq!(rows[0]["selected"], 7);
		assert_eq!(rows[0]["outside"], 2);
		assert_eq!(rows[0]["deferred"], 1);
		assert_eq!(rows[0]["skipped_future_patches"], 3);
		assert_eq!(rows[0]["source_position"], 20);
		assert_eq!(rows[0]["source_total"], 100);
		assert!(rows[0]["root_total_bytes"].as_u64().unwrap() > 0);
		assert!(rows[0]["root_free_bytes"].is_number());
		assert!(rows[0]["database_volume_free_bytes"].is_null());
		assert!(rows[0]["database_bytes"].as_u64().unwrap() > 0);
		assert_eq!(rows[1]["source_position"], 22);
		assert_eq!(rows[2]["complete"], true);

		for ordinal in 11..=14 {
			p.ordinal = ordinal;
			import.spansh(&[json!({"coords":[1,2,3],"population":10})]);
			import.snapshot(&p).await?;
		}
		let ordinals: Vec<i64> = sqlx::query_scalar(
			"SELECT ordinal FROM edda_galaxy.coverage_snapshot ORDER BY ordinal",
		)
		.fetch_all(&mut db)
		.await?;
		assert_eq!(ordinals, [12, 13, 14]);
		let continuations: i64 =
			sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.coverage_import_categories")
				.fetch_one(&mut db)
				.await?;
		assert_eq!(continuations, 3);
		let restored = import.resume(13).await?.context("restore coverage")?;
		assert_eq!(restored.snapshot().0["systems"], 3);
		assert!(import.resume(11).await?.is_none());
		let mut resumed = import.resume(16).await?.context("restore with gap")?;
		assert_eq!(resumed.resumed_gap_ordinals, 2);
		resumed.spansh(&json!({"coords":[0,0,0]}));
		assert_eq!(resumed.snapshot().0["resumed_gap_ordinals"], 2);
		Ok(())
	}

	#[tokio::test]
	#[ignore = "requires a disposable PostgreSQL test database"]
	async fn coverage_reporting_postgres_missing_tables_disable_writes() -> Result<()> {
		let database = TestDatabase::create().await?;
		let root = tempfile::tempdir()?;
		let mut import = fixture(&database, root.path()).await?;
		import.publish(&Progress::default(), None, false).await;
		assert!(import.db.is_none());
		assert!(import.tallies.is_none());
		assert!(import.config.missing.load(Ordering::Relaxed));
		import
			.publish(
				&Progress {
					complete: true,
					..Progress::default()
				},
				None,
				true,
			)
			.await;
		Ok(())
	}

	#[tokio::test]
	#[ignore = "requires a disposable PostgreSQL test database"]
	async fn coverage_reporting_postgres_store_rescan() -> Result<()> {
		let database = TestDatabase::create().await?;
		let mut db = database.connect().await?;
		edda_galaxy::migrate(&mut db).await?;
		let id = rescan(&mut db, None, 20).await?;
		let empty = read_snapshot(&mut db, id).await?;
		assert_eq!(empty["systems"], 0);
		assert_eq!(empty["people"], "0");
		assert_eq!(empty["bounds"], Value::Null);
		assert_eq!(empty["detail_grid"], Value::Null);
		assert_eq!(empty["evidence"], json!({"sources":[],"eddn_days":[]}));
		let spec = Detail {
			x: 0.,
			z: 0.,
			half_extent_ly: 10.,
		}
		.grid()?;
		let mut tallies = Tallies::new(Some(spec));
		for (i, record) in [
			json!({"name":"Sol","coords":[0,0,0],"population":18446744073709551615u64,"primaryEconomy":"$economy_HighTech;","stations":[{"type":"Coriolis Starport"},{"type":"FleetCarrier"}]}),
			json!({"name":"Synthetic","coords":[45001,-6000,80000],"population":0}),
			json!({"coords":[-45001,5000,-30000]}),
		].into_iter().enumerate() {
			sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data) VALUES ('live','system',$1,$2)")
				.bind(i.to_string()).bind(&record).execute(&mut db).await?;
			tallies.spansh(&record);
		}
		sqlx::raw_sql(
			r#"INSERT INTO edda_galaxy.entity(world,kind,key,data) VALUES
			('live','station','1','{"type":"Coriolis Starport"}'),
			('live','station','2','{"type":"FleetCarrier"}'),
			('legacy','system','3','{"coords":[9999,9999,9999]}');
			INSERT INTO edda_galaxy.evidence(hash,source,observed_at) VALUES
			('a','eddn-live','2026-01-01T23:59:59Z'),
			('b','edgalaxydata:fixture','2026-01-01T02:59:59+02:00'),
			('c',repeat('b',64),'2200-01-01T00:00:00Z'),
			('d','other','2026-01-03T00:00:00Z')"#,
		)
		.execute(&mut db)
		.await?;
		let mut last = id;
		for _ in 0..3 {
			last = rescan(&mut db, Some(spec), 20).await?;
		}
		let mut stored = read_snapshot(&mut db, last).await?;
		assert_eq!(stored["evidence"]["eddn_days"], json!([["2026-01-01", 1]]));
		let sources = stored["evidence"]["sources"].as_array().unwrap();
		assert!(
			sources
				.iter()
				.any(|s| s["label"] == "Spansh dump" && s["future_dated"] == 1)
		);
		assert!(
			sources.iter().any(|s| s["label"] == "EDDN archives"
				&& s["first_seen"] == "2026-01-01T00:59:59.000000Z")
		);
		assert!(sources.iter().any(|s| s["label"] == "other"));
		stored["evidence"] = Value::Null;
		let expected = tallies.snapshot().0;
		// JSONB normalizes integral float literals from some producers.
		for field in expected.as_object().unwrap().keys() {
			if field == "bounds"
				|| field == "landmarks"
				|| field == "height"
				|| field.ends_with("_grid")
			{
				continue;
			}
			assert_eq!(stored[field], expected[field], "{field}");
		}
		assert_eq!(
			stored["galaxy_grid"]["cells"],
			expected["galaxy_grid"]["cells"]
		);
		assert_eq!(
			stored["detail_grid"]["cells"],
			expected["detail_grid"]["cells"]
		);
		assert_eq!(stored["height"]["bins"], expected["height"]["bins"]);
		assert_eq!(stored["bounds"]["min"][0].as_f64(), Some(-45001.));
		assert_eq!(stored["landmarks"][0]["name"], "Sol");
		let ids: Vec<i64> = sqlx::query_scalar(
			"SELECT id FROM edda_galaxy.coverage_snapshot WHERE kind='store' ORDER BY id",
		)
		.fetch_all(&mut db)
		.await?;
		assert_eq!(ids.len(), 3);
		assert!(!ids.contains(&id));
		Ok(())
	}

	async fn read_snapshot(db: &mut PgConnection, id: i64) -> Result<Value> {
		Ok(sqlx::query_scalar(
			"SELECT data FROM edda_galaxy.coverage_snapshot WHERE id=$1 AND complete",
		)
		.bind(id)
		.fetch_one(db)
		.await?)
	}
}
