use crate::{
	Progress,
	coverage::{self, Continuation, Detail, GridSpec, Tallies},
};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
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
pub(crate) const WRITE_DEADLINE: Duration = Duration::from_secs(2);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(600);
const SIZE_INTERVAL: Duration = Duration::from_secs(300);
const SIZE_DEADLINE: Duration = Duration::from_millis(250);

#[derive(Clone, Default)]
pub struct Config {
	pub database_volume_path: Option<PathBuf>,
	pub coverage_detail: Option<Detail>,
	pub fence: Option<crate::maintenance::Fence>,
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
	fn progress_due(&self, now: Instant, force: bool) -> bool {
		force
			|| self
				.progress
				.is_none_or(|last| now.duration_since(last) >= PROGRESS_INTERVAL)
	}

	fn snapshot_due(&self, now: Instant, complete: bool) -> bool {
		complete || now.duration_since(self.snapshot) >= SNAPSHOT_INTERVAL
	}
}

pub(crate) struct Retry {
	next: Option<Instant>,
	delay: Duration,
}

impl Default for Retry {
	fn default() -> Self {
		Self {
			next: None,
			delay: Duration::from_secs(1),
		}
	}
}

impl Retry {
	pub(crate) fn ready(&self, now: Instant) -> bool {
		self.next.is_none_or(|next| now >= next)
	}

	pub(crate) fn failed(&mut self, now: Instant) -> Instant {
		let next = now + self.delay;
		self.next = Some(next);
		self.delay = (self.delay * 2).min(MAX_RETRY_DELAY);
		next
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
	options: Option<PgConnectOptions>,
	db: Option<PgConnection>,
	cadence: Cadence,
	retry: Retry,
	database_size: Option<(Instant, Option<i64>)>,
	tallies: Option<Tallies>,
	warned: bool,
}

impl Import {
	pub async fn open(
		root: &Path,
		url: Option<&str>,
		config: Config,
		source: String,
		total: u64,
		detail: Option<GridSpec>,
		p: &Progress,
	) -> Self {
		let canonical_root = root
			.canonicalize()
			.ok()
			.and_then(|path| path.into_os_string().into_string().ok());
		let options = canonical_root
			.as_ref()
			.and(url)
			.and_then(|url| edda_pg_session::connect_options(Some(url)).ok());
		let missing = config.missing.load(Ordering::Relaxed);
		let mut tallies = Tallies::new(detail);
		tallies.resumed_gap_ordinals = p.ordinal;
		let mut import = Self {
			key: ImportKey {
				root: canonical_root.unwrap_or_default(),
				scope_hash: p.scope_hash.clone(),
				source,
			},
			config,
			total,
			options,
			db: None,
			cadence: Cadence {
				progress: None,
				snapshot: Instant::now(),
			},
			retry: Retry::default(),
			database_size: None,
			tallies: (!missing).then_some(tallies),
			warned: false,
		};
		if missing {
			return import;
		}
		if import.options.is_none() {
			import.warn("invalid reporting connection options or canonical root");
			return import;
		}
		if p.ordinal != 0 {
			let attempt = tokio::time::timeout(WRITE_DEADLINE, async {
				import.connect().await?;
				if let Some(tallies) = import.resume(p.ordinal).await? {
					import.tallies = Some(tallies);
				}
				Ok(())
			})
			.await;
			if !import.record_attempt(attempt) {
				import.retry.failed(Instant::now());
			}
		}
		import
	}

	async fn connect(&mut self) -> Result<()> {
		let options = self
			.options
			.as_ref()
			.context("missing reporting connection options")?;
		self.db = Some(PgConnection::connect_with(options).await?);
		Ok(())
	}

	async fn resume(&mut self, ordinal: u64) -> Result<Option<Tallies>> {
		let db = self.db.as_mut().context("missing reporting connection")?;
		let mut tx = db.begin().await?;
		short_timeout(&mut tx).await?;
		// A prior traversal of the source can have a checkpoint ahead of this
		// one (e.g. archive replay or recovery from a local backup).
		let saved: Option<(i64, Value, sqlx::types::Json<Continuation>, String)> = sqlx::query_as(
			"SELECT s.ordinal, s.data, c.data, to_char(s.observed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')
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
		if let Some((saved, data, categories, published_at)) = saved {
			let mut tallies =
				Tallies::restore(&data, categories.0, published_at.parse::<DateTime<Utc>>()?)?;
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
		self.publish_at(p, position, stopping, Instant::now()).await;
	}

	async fn publish_at(
		&mut self,
		p: &Progress,
		position: Option<u64>,
		stopping: bool,
		now: Instant,
	) {
		if self.config.missing.load(Ordering::Relaxed) {
			self.db = None;
			self.tallies = None;
			return;
		}
		if self.options.is_none() || !self.retry.ready(now) {
			return;
		}
		let progress_due = self.cadence.progress_due(now, stopping || p.complete);
		let snapshot_due = self.cadence.snapshot_due(now, p.complete);
		if !progress_due && !snapshot_due {
			return;
		}
		if self.db.is_none() {
			let attempt = tokio::time::timeout(WRITE_DEADLINE, self.connect()).await;
			if !self.record_attempt(attempt) {
				self.retry.failed(Instant::now());
				return;
			}
		}
		let mut success = true;
		if progress_due {
			let attempt = tokio::time::timeout(WRITE_DEADLINE, async {
				let bytes = self.database_bytes(now).await;
				self.progress(p, position, stopping, bytes).await
			})
			.await;
			if self.record_attempt(attempt) {
				self.cadence.progress = Some(now);
			} else {
				success = false;
			}
		}
		if snapshot_due && self.db.is_some() {
			let attempt = tokio::time::timeout(WRITE_DEADLINE, self.snapshot(p)).await;
			if self.record_attempt(attempt) {
				self.cadence.snapshot = now;
			} else {
				success = false;
			}
		}
		if success {
			self.retry = Retry::default();
			if std::mem::take(&mut self.warned) {
				eprintln!("galaxy import telemetry: publication recovered");
			}
		} else {
			self.retry.failed(Instant::now());
		}
	}

	async fn database_bytes(&mut self, now: Instant) -> Option<i64> {
		if let Some((sampled, bytes)) = self.database_size
			&& now.duration_since(sampled) < SIZE_INTERVAL
		{
			return bytes;
		}
		let options = self.options.as_ref()?;
		// A separate connection keeps a slow or canceled size probe out of the
		// progress transaction. The probe has only a fraction of its deadline.
		let bytes = tokio::time::timeout(SIZE_DEADLINE, async {
			let mut db = PgConnection::connect_with(options).await?;
			sqlx::query("SET statement_timeout = '200ms'")
				.execute(&mut db)
				.await?;
			sqlx::query_scalar("SELECT pg_database_size(current_database())")
				.fetch_one(&mut db)
				.await
		})
		.await
		.ok()
		.and_then(Result::ok);
		self.database_size = Some((now, bytes));
		bytes
	}

	async fn progress(
		&mut self,
		p: &Progress,
		position: Option<u64>,
		stopping: bool,
		bytes: Option<i64>,
	) -> Result<()> {
		let root_path = Path::new(&self.key.root);
		let (root_free, root_total) = disk(Some(root_path));
		let (volume_free, volume_total) = disk(self.config.database_volume_path.as_deref());
		let db = self.db.as_mut().context("missing reporting connection")?;
		let mut tx = db.begin().await?;
		short_timeout(&mut tx).await?;
		if let Some(fence) = &self.config.fence {
			fence.check(&mut tx).await?;
		}
		self.key.lock(&mut tx).await?;
		sqlx::query(
			"INSERT INTO edda_galaxy.import_progress (
				root, scope_hash, source, observed_at, ordinal, selected, outside, deferred,
				complete, skipped_future_patches, source_position, source_total, root_free_bytes,
				root_total_bytes, database_volume_free_bytes, database_volume_total_bytes, database_bytes
			)
			SELECT $1,$2,$3,clock_timestamp(),$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16
			WHERE $17 OR NOT EXISTS (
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
		.bind(bytes)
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
		let (mut data, categories) = tallies.snapshot();
		coverage::fit_snapshot(&mut data)?;
		let db = self.db.as_mut().context("missing reporting connection")?;
		let mut tx = db.begin().await?;
		short_timeout(&mut tx).await?;
		if let Some(fence) = &self.config.fence {
			fence.check(&mut tx).await?;
		}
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
	fn record_attempt(&mut self, result: Result<Result<()>, tokio::time::error::Elapsed>) -> bool {
		match result {
			Ok(Ok(())) => return true,
			Ok(Err(err)) => self.failed(&err),
			Err(_) => self.timed_out(),
		}
		false
	}

	fn failed(&mut self, err: &anyhow::Error) {
		let error = err.downcast_ref::<sqlx::Error>();
		let code = error
			.and_then(sqlx::Error::as_database_error)
			.and_then(sqlx::error::DatabaseError::code);
		match code.as_deref() {
			Some("42P01") => {
				if !self.config.missing.swap(true, Ordering::Relaxed) {
					eprintln!(
						"warning: galaxy import telemetry: tables missing; run migrate before the next import"
					);
				}
				self.db = None;
				self.tallies = None;
			}
			Some("57014") => self.timed_out(),
			_ => {
				if matches!(
					error,
					Some(sqlx::Error::Io(_) | sqlx::Error::Tls(_) | sqlx::Error::Protocol(_))
				) || code.is_some_and(|code| {
					code.starts_with("08") || matches!(code.as_ref(), "57P01" | "57P02" | "57P03")
				}) {
					self.db = None;
				}
				self.warn("publication or restore failed; will retry");
			}
		}
	}

	fn timed_out(&mut self) {
		self.warn("database deadline exceeded; will retry");
		// A canceled query can leave protocol work queued on this connection.
		self.db = None;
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

pub(crate) async fn short_timeout(db: &mut PgConnection) -> Result<()> {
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
	spansh: Option<Value>,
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
	let (observed_at, mut data): (String, Value) = sqlx::query_as(include_str!("coverage.sql"))
		.bind(serde_json::to_value(coverage::GALAXY)?)
		.bind(detail.map(serde_json::to_value).transpose()?)
		.bind(detail.and_then(|d| d.max.map(|[x, _]| x)))
		.bind(detail.and_then(|d| d.max.map(|[_, z]| z)))
		.fetch_one(&mut *read)
		.await?;
	read.commit().await?;
	if let Some(spansh) = spansh {
		data["spansh_coverage"] = spansh;
	}
	coverage::fit_snapshot(&mut data)?;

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
		assert!(cadence.progress_due(start, false)); // Due until a publication succeeds.
		cadence.progress = Some(start);
		assert!(!cadence.progress_due(start + Duration::from_secs(59), false));
		assert!(cadence.progress_due(start + Duration::from_secs(60), false));
		assert!(cadence.progress_due(start + Duration::from_secs(1), true));
		assert!(!cadence.snapshot_due(start + Duration::from_secs(599), false));
		assert!(cadence.snapshot_due(start + Duration::from_secs(600), false));
		assert!(cadence.snapshot_due(start + Duration::from_secs(1), true));
		cadence.snapshot = start + SNAPSHOT_INTERVAL;
		assert!(!cadence.snapshot_due(cadence.snapshot, false));
	}

	#[test]
	fn coverage_reporting_reconnect_backoff() {
		let mut now = Instant::now();
		let mut retry = Retry::default();
		assert!(retry.ready(now));
		for delay in [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 600, 600] {
			retry.failed(now);
			let due = now + Duration::from_secs(delay);
			assert!(!retry.ready(due.checked_sub(Duration::from_millis(1)).unwrap()));
			assert!(retry.ready(due));
			now = due;
		}
		retry = Retry::default();
		assert!(retry.ready(now));
		retry.failed(now);
		assert!(retry.ready(now + Duration::from_secs(1)));
	}

	async fn fixture(options: PgConnectOptions, root: &Path) -> Result<Import> {
		let db = PgConnection::connect_with(&options).await?;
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
			options: Some(options),
			db: Some(db),
			cadence: Cadence {
				progress: None,
				snapshot: Instant::now(),
			},
			retry: Retry::default(),
			database_size: None,
			tallies: Some(Tallies::new(None)),
			warned: false,
		})
	}

	async fn assert_migrations(db: &mut sqlx::PgConnection, expected: &[i32]) -> Result<()> {
		let versions: Vec<i32> =
			sqlx::query_scalar("SELECT version FROM edda_galaxy.migration ORDER BY version")
				.fetch_all(db)
				.await?;
		assert_eq!(versions, expected);
		Ok(())
	}

	/// Return to the older tables with online migrations 37 and 38. This first puts
	/// back what migration 0064 dropped, without its privileges.
	const REWIND: &str = "CREATE INDEX galaxy_system_xy ON edda_galaxy.entity USING gist (point((data->'coords'->>0)::float8,(data->'coords'->>1)::float8)) WHERE world='live' AND kind='system' AND data ? 'coords';
			CREATE VIEW edda_galaxy.baseline_chunk AS SELECT hash, payload, raw_bytes, raw_system_bytes, entries, refs FROM edda_galaxy.system_record_chunk;
			CREATE VIEW edda_galaxy.baseline_system AS SELECT address, chunk, ordinal, source_digest, source_batch FROM edda_galaxy.system_record_location;
			DELETE FROM edda_galaxy.migration WHERE version=64;
			DROP TABLE edda_galaxy.query_component, edda_galaxy.query_window, edda_galaxy.query_statement, edda_galaxy.query_window_summary, edda_galaxy.query_finding, edda_galaxy.query_collector_status, edda_galaxy.coverage_import_categories, edda_galaxy.coverage_snapshot, edda_galaxy.import_progress, edda_galaxy.archive_receipt, edda_galaxy.backfill_cursor, edda_galaxy.maintenance_lease, edda_galaxy.maintenance_status, edda_galaxy.body_signal, edda_galaxy.body_value, edda_galaxy.body_footfall, edda_galaxy.station_stock, edda_galaxy.body_organic, edda_galaxy.backfill_toast_cursor, edda_galaxy.explorer_generation, edda_galaxy.explorer_tile, edda_galaxy.eddn_recent_outcome, edda_galaxy.eddn_worker_status;
			DROP INDEX edda_galaxy.galaxy_system_record_location_chunk, edda_galaxy.galaxy_system_prefix, edda_galaxy.galaxy_system_xz, edda_galaxy.galaxy_system_settled_xz, edda_galaxy.galaxy_system_described_xz;
			DELETE FROM edda_galaxy.migration WHERE version IN (44,46,48,50,51,52,53,54,56,57,58,60,61,62,63,65,66,67)";

	#[tokio::test]
	#[ignore = "requires a disposable PostgreSQL test database"]
	async fn coverage_reporting_postgres_import_progress_and_retention() -> Result<()> {
		#[cfg(unix)]
		let pg =
			edda_test_support::IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
		#[cfg(unix)]
		let database = pg.create_database().await?;
		#[cfg(not(unix))]
		let database = TestDatabase::create().await?;
		let mut db = database.connect().await?;
		edda_galaxy::migrate(&mut db).await?;
		edda_galaxy::migrate(&mut db).await?;
		let transactional = [
			36, 44, 45, 47, 48, 49, 51, 52, 53, 54, 56, 57, 58, 59, 60, 61, 63, 65, 66, 67,
		];
		assert_migrations(&mut db, &transactional).await?;
		edda_galaxy::migrate_online(&mut db).await?;
		assert_migrations(
			&mut db,
			&[
				36, 37, 38, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 56, 57, 58, 59, 60, 61, 62,
				63, 64, 65, 66, 67,
			],
		)
		.await?;
		// Recreate an installation with the two older online indexes.
		sqlx::raw_sql(REWIND).execute(&mut db).await?;
		edda_galaxy::migrate(&mut db).await?;
		assert_migrations(
			&mut db,
			&[
				36, 37, 38, 44, 45, 47, 48, 49, 51, 52, 53, 54, 56, 57, 58, 59, 60, 61, 63, 65, 66,
				67,
			],
		)
		.await?;

		let root = tempfile::tempdir()?;
		let mut import = fixture(database.options(), root.path()).await?;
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
	async fn coverage_reporting_postgres_reconnect_preserves_tallies() -> Result<()> {
		let database = TestDatabase::create().await?;
		let mut db = database.connect().await?;
		edda_galaxy::migrate(&mut db).await?;
		let root = tempfile::tempdir()?;
		let mut import = fixture(database.options(), root.path()).await?;
		let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
			.fetch_one(import.db.as_mut().context("reporting connection")?)
			.await?;
		let terminated: bool = sqlx::query_scalar(
			"SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname=current_database() AND pid=$1",
		)
		.bind(pid)
		.fetch_one(&mut db)
		.await?;
		assert!(terminated);

		let record = json!({"coords":[1,2,3]});
		import.spansh(std::slice::from_ref(&record));
		let mut p = Progress {
			ordinal: 1,
			selected: 1,
			..Progress::default()
		};
		import.publish(&p, None, false).await;
		assert!(import.db.is_none());
		assert!(import.warned);
		let next = import.retry.next.context("scheduled reconnect")?;
		p.ordinal = 2;
		p.selected = 2;
		p.complete = true;
		import.spansh(&[record]);
		// Even forced samples honor backoff. An unavailable size sample also
		// allows the recovered publication to commit with NULL database_bytes.
		import.database_size = Some((next, None));
		import
			.publish_at(
				&p,
				Some(100),
				false,
				next.checked_sub(Duration::from_millis(1)).unwrap(),
			)
			.await;
		assert!(import.db.is_none());
		import.publish_at(&p, Some(100), false, next).await;
		assert!(import.db.is_some());
		assert!(!import.warned);
		assert!(import.retry.next.is_none());
		let progress: (i64, bool, Option<i64>) = sqlx::query_as(
			"SELECT ordinal, complete, database_bytes FROM edda_galaxy.import_progress",
		)
		.fetch_one(&mut db)
		.await?;
		assert_eq!(progress, (2, true, None));
		let data: Value = sqlx::query_scalar(
			"SELECT data FROM edda_galaxy.coverage_snapshot WHERE ordinal=2 AND complete",
		)
		.fetch_one(&mut db)
		.await?;
		assert_eq!(data["systems"], 2);
		Ok(())
	}

	#[tokio::test]
	#[ignore = "requires a disposable PostgreSQL test database"]
	async fn coverage_reporting_postgres_missing_tables_disable_writes() -> Result<()> {
		let database = TestDatabase::create().await?;
		let root = tempfile::tempdir()?;
		let mut import = fixture(database.options(), root.path()).await?;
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
		#[cfg(unix)]
		let pg = edda_test_support::IsolatedPostgres::start().await?;
		#[cfg(unix)]
		let database = pg.create_database().await?;
		#[cfg(not(unix))]
		let database = TestDatabase::create().await?;
		let mut db = database.connect().await?;
		edda_galaxy::migrate(&mut db).await?;
		let id = rescan(&mut db, None, 20, None).await?;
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
		let records = seed_rescan_systems(&mut db).await?;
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
			last = rescan(&mut db, Some(spec), 20, None).await?;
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
		let age_reference = stored["age_reference"]
			.as_str()
			.context("store snapshot age reference")?
			.parse()?;
		let mut tallies = Tallies::at(Some(spec), age_reference);
		for record in &records {
			tallies.spansh(record);
		}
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
		assert_eq!(
			stored["detail_grid"]["cells"][0][4],
			json!([0, 0, 0, 0, 0, 0, 1, 0])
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

	async fn seed_rescan_systems(db: &mut PgConnection) -> Result<[Value; 3]> {
		let clock = "2010-01-01T00:00:00.000000000Z";
		let records = [
			json!({"name":"Sol","coords":[0,0,0],"date":clock,"population":18_446_744_073_709_551_615_u64,"primaryEconomy":"$economy_HighTech;","stations":[{"type":"Coriolis Starport"},{"type":"FleetCarrier"}]}),
			json!({"name":"Synthetic","coords":[45001,-6000,80000],"population":0}),
			json!({"coords":[-45001,5000,-30000]}),
		];
		for (i, record) in records.iter().enumerate() {
			let clocks = record["date"]
				.as_str()
				.map_or_else(|| json!([]), |date| json!([[date, "fixture", "spansh"]]));
			sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance) VALUES ('live','system',$1,$2,$3)")
				.bind(i.to_string())
				.bind(record)
				.bind(json!({"x":{},"v":clocks}))
				.execute(&mut *db)
				.await?;
		}
		Ok(records)
	}

	#[tokio::test]
	#[ignore = "requires an owned IsolatedPostgres cluster"]
	async fn coverage_reporting_age_buckets_match_importer() -> Result<()> {
		use chrono::{SecondsFormat, TimeDelta};
		use edda_test_support::IsolatedPostgres;

		let pg = IsolatedPostgres::start().await?;
		let mut db = pg.connect().await?;
		edda_galaxy::migrate(&mut db).await?;
		let mut tx = db.begin().await?;
		let observed_at: String = sqlx::query_scalar(
			r#"SELECT to_char(transaction_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"')"#,
		)
		.fetch_one(&mut *tx)
		.await?;
		let observed_at: DateTime<Utc> = observed_at.parse()?;
		let spec = Detail {
			x: 0.,
			z: 0.,
			half_extent_ly: 10.,
		}
		.grid()?;
		let [max_x, max_z] = spec.max.context("fixture detail extents")?;
		let mut tallies = Tallies::at(Some(spec), observed_at);
		// A plotted route does not count as an observation of the system.
		let plotted = observed_at.to_rfc3339_opts(SecondsFormat::Nanos, true);
		for (key, days) in [
			Some(0),
			Some(1),
			Some(7),
			Some(30),
			Some(90),
			Some(365),
			Some(1095),
			None,
			Some(-1),
		]
		.into_iter()
		.enumerate()
		{
			let clock = days.map(|days| {
				(observed_at - TimeDelta::days(days)).to_rfc3339_opts(SecondsFormat::Nanos, true)
			});
			let provenance = clock.as_ref().map_or_else(
				|| json!({"x":{},"v":[[plotted,"fixture","route:fixture"]]}),
				|clock| {
					json!({
						"x":{"coords":1},
						"v":[["2010-01-01T00:00:00.000000000Z","fixture","spansh"],[clock,"fixture","spansh"],[plotted,"fixture","route:fixture"]]
					})
				},
			);
			let system = json!({"coords":[0,0,0],"date":clock});
			sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance) VALUES ('live','system',$1,$2,$3)")
				.bind(key.to_string())
				.bind(&system)
				.bind(provenance)
				.execute(&mut *tx)
				.await?;
			tallies.spansh(&system);
		}
		let (_, stored): (String, Value) = sqlx::query_as(include_str!("coverage.sql"))
			.bind(serde_json::to_value(coverage::GALAXY)?)
			.bind(serde_json::to_value(spec)?)
			.bind(max_x)
			.bind(max_z)
			.fetch_one(&mut *tx)
			.await?;
		let (imported, _) = tallies.snapshot();
		assert_eq!(stored["schema"], 2);
		assert_eq!(stored["age_reference"], imported["age_reference"]);
		for grid in ["galaxy_grid", "detail_grid"] {
			assert_eq!(stored[grid]["cells"][0][4], json!([1, 1, 1, 1, 1, 1, 1, 2]));
			assert_eq!(stored[grid]["cells"], imported[grid]["cells"]);
		}
		tx.rollback().await?;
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
