//! Per-root overall ceiling with periodic allocation and pinned-source reservation.
#[cfg(target_os = "macos")]
mod macos;
use crate::{
	download::Artifact,
	storage,
	storage_limit::{CONFIG_FILE, StorageLimit},
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
#[cfg(test)]
use edda_galaxy_contract::OVERALL_CEILING_BYTES;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row};
use std::{
	collections::HashSet,
	fs,
	os::unix::fs::MetadataExt,
	path::{Path, PathBuf},
	time::{Duration, Instant},
};
#[path = "budget/ledger.rs"]
mod ledger;
pub use ledger::{bind_ledger, ledger_configured};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(30);
// Queue storage is now a bounded set of SQLite/WAL files. The ten-minute
// allowance needed for the legacy million-file directory is no longer needed.
// This operational deadline does not change the numeric storage cap/margin.
const AUDIT_TIMEOUT: Duration = Duration::from_secs(120);

fn totals(limit: &StorageLimit, anchor_bytes: u64, charges: [u64; 5]) -> Result<u64> {
	ensure!(
		anchor_bytes > 0 && limit.admits(anchor_bytes),
		"source anchor cannot fit within the configured overall storage ceiling ({:?} bytes)",
		limit.ceiling_bytes
	);
	charges
		.into_iter()
		.try_fold(0u64, |sum, n| sum.checked_add(n).context("budget overflow"))
}

pub fn next_delay(report: &Value, interval: Duration) -> Duration {
	if let Some(remaining) = report["ledger_remaining_ms"].as_u64() {
		return interval.min(Duration::from_millis(remaining / 2));
	}
	interval.saturating_sub(Duration::from_millis(
		report["filesystem_sample_age_ms"].as_u64().unwrap_or(0),
	))
}

#[derive(Serialize, Deserialize)]
struct Config {
	full_manifest: Artifact,
	include_paths: Vec<PathBuf>,
	margin_bytes: u64,
	#[serde(default)]
	source: Option<Source>,
	#[serde(flatten)]
	limit: StorageLimit,
}
#[derive(Serialize, Deserialize)]
struct Source {
	path: PathBuf,
	dev: u64,
	ino: u64,
}
pub fn configure(
	root: &Path,
	a: &Artifact,
	paths: Vec<PathBuf>,
	margin: u64,
	source: Option<PathBuf>,
	limit: StorageLimit,
) -> Result<()> {
	limit.validate()?;
	a.validate(false)?;
	ensure!(
		a.kind == "full",
		"budget anchor must be a full compressed dump manifest"
	);
	ensure!(
		a.encoding != "raw",
		"budget requires a compressed full dump"
	);
	totals(&limit, a.bytes, [0; 5])?;
	let paths = paths
		.into_iter()
		.map(fs::canonicalize)
		.collect::<std::io::Result<Vec<_>>>()?;
	let source = source
		.map(|path| -> Result<Source> {
			ensure!(
				!fs::symlink_metadata(&path)?.file_type().is_symlink(),
				"source must not be a symlink"
			);
			let path = fs::canonicalize(path)?;
			ensure!(
				std::iter::once(fs::canonicalize(root)?)
					.chain(paths.iter().cloned())
					.any(|p| path.starts_with(p)),
				"include paths must cover source path"
			);
			let m = fs::metadata(&path)?;
			ensure!(
				m.is_file() && m.len() <= a.bytes,
				"source length exceeds pinned size or is not a file"
			);
			Ok(Source {
				path,
				dev: m.dev(),
				ino: m.ino(),
			})
		})
		.transpose()?;
	storage::atomic(
		&root.join(CONFIG_FILE),
		&Config {
			full_manifest: a.clone(),
			include_paths: paths,
			margin_bytes: margin,
			source,
			limit,
		},
	)
}
pub fn ensure_import(root: &Path, a: &Artifact) -> Result<()> {
	if ledger_configured(root)? {
		return Ok(());
	}
	let config_path = root.join(CONFIG_FILE);
	if config_path.try_exists()? {
		if a.kind == "full" {
			let config: Config = storage::load(&config_path)?;
			ensure!(
				config.full_manifest.kind == "full",
				"use a separate root for the full import"
			);
		}
		return Ok(());
	}
	let limit = StorageLimit::default();
	if !matches!(a.kind.as_str(), "day" | "week" | "month") {
		return configure(root, a, vec![], 21_474_836_480, None, limit);
	}
	// A rolling-only root tracks files it actually retains. There is no full
	// artifact or future full-download reservation in this root.
	totals(&limit, a.bytes, [0; 5])?;
	storage::atomic(
		&config_path,
		&Config {
			full_manifest: a.clone(),
			include_paths: Vec::new(),
			margin_bytes: 21_474_836_480,
			source: None,
			limit,
		},
	)
}
// Physical allocation includes temporary files. Dedupe overlapping paths and adopted hardlinks.
#[cfg(test)]
fn allocated(path: &Path, seen: &mut HashSet<(u64, u64)>) -> Result<u64> {
	allocated_until(path, seen, None)
}
fn check_deadline(deadline: Option<Instant>) -> Result<()> {
	if deadline.is_some_and(|end| Instant::now() >= end) {
		return Err(std::io::Error::new(
			std::io::ErrorKind::TimedOut,
			"filesystem audit deadline elapsed",
		)
		.into());
	}
	Ok(())
}
/// Whether reading the budget may work again soon. A budget that was read and
/// refuses admission is final.
pub fn unreadable_for_now(error: &anyhow::Error) -> bool {
	edda_eddn::retry::is_transient(error)
		|| error.chain().any(|cause| {
			cause.is::<tokio::time::error::Elapsed>()
				|| matches!(
					cause.downcast_ref::<sqlx::Error>(),
					Some(sqlx::Error::Io(_))
				)
				|| cause
					.downcast_ref::<sqlx::Error>()
					.and_then(sqlx::Error::as_database_error)
					.and_then(sqlx::error::DatabaseError::code)
					.is_some_and(|code| {
						// Connection failures, too many connections, and a server
						// that stops or starts.
						code.starts_with("08")
							|| matches!(&*code, "53300" | "57P01" | "57P02" | "57P03")
					})
		})
}
fn allocated_until(
	path: &Path,
	seen: &mut HashSet<(u64, u64)>,
	deadline: Option<Instant>,
) -> Result<u64> {
	check_deadline(deadline)?;
	let m =
		fs::symlink_metadata(path).with_context(|| format!("budget path {}", path.display()))?;
	ensure!(
		!m.file_type().is_symlink(),
		"budget paths must not contain symlinks: {}",
		path.display()
	);
	if !seen.insert((m.dev(), m.ino())) {
		return Ok(0);
	}
	let mut bytes = m.blocks().checked_mul(512).context("allocation overflow")?;
	if m.is_dir() {
		bytes = bytes
			.checked_add(directory_allocated(path, seen, deadline)?)
			.context("allocation overflow")?;
	}
	Ok(bytes)
}
fn vanished(e: &anyhow::Error) -> bool {
	e.downcast_ref::<std::io::Error>()
		.is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}
fn directory_allocated(
	path: &Path,
	seen: &mut HashSet<(u64, u64)>,
	deadline: Option<Instant>,
) -> Result<u64> {
	#[cfg(target_os = "macos")]
	if let Some(bytes) = macos::directory_allocated(path, seen, deadline)? {
		return Ok(bytes);
	}
	let mut bytes = 0u64;
	for e in fs::read_dir(path)? {
		match allocated_until(&e?.path(), seen, deadline) {
			Ok(n) => bytes = bytes.checked_add(n).context("allocation overflow")?,
			// Queue cleanup / atomic publication can race the scan; next sample catches it.
			Err(e) if vanished(&e) => {}
			Err(e) => return Err(e),
		}
	}
	Ok(bytes)
}
// Sample source length BEFORE traversal: concurrent append can only over-reserve.
fn source_state(root: &Path, config: &Config) -> Result<fs::Metadata> {
	let fallback = root
		.join("artifacts")
		.join(format!("{}.artifact", config.full_manifest.id()));
	let path = config
		.source
		.as_ref()
		.map_or(fallback.as_path(), |s| s.path.as_path());
	let m = fs::symlink_metadata(path).context("budget source unavailable")?;
	ensure!(
		m.is_file() && m.len() <= config.full_manifest.bytes,
		"budget source wrong size/type"
	);
	if let Some(source) = &config.source {
		ensure!(
			(m.dev(), m.ino()) == (source.dev, source.ino),
			"budget source inode changed"
		);
	} else {
		ensure!(
			m.len() == config.full_manifest.bytes,
			"automatic budget anchor must be complete"
		);
	}
	Ok(m)
}
fn filesystem_report(root: &Path, config: &Config) -> Result<(u64, u64, Vec<Value>)> {
	filesystem_report_until(root, config, None)
}
fn filesystem_report_until(
	root: &Path,
	config: &Config,
	deadline: Option<Instant>,
) -> Result<(u64, u64, Vec<Value>)> {
	let source = (config.full_manifest.kind == "full")
		.then(|| source_state(root, config))
		.transpose()?;
	let remaining = source
		.as_ref()
		.map_or(0, |m| config.full_manifest.bytes - m.len());
	let mut seen = HashSet::new();
	let mut paths = Vec::new();
	let mut filesystem = 0u64;
	for p in std::iter::once(root).chain(config.include_paths.iter().map(PathBuf::as_path)) {
		let n = allocated_until(p, &mut seen, deadline)?;
		filesystem = filesystem.checked_add(n).context("allocation overflow")?;
		paths.push(json!({"path":p,"additional_allocated_bytes":n}));
	}
	ensure!(
		source.is_none_or(|m| seen.contains(&(m.dev(), m.ino()))),
		"include paths no longer cover source"
	);
	Ok((filesystem, remaining, paths))
}

#[derive(Serialize, Deserialize)]
struct FilesystemSample {
	config_digest: String,
	completed_at: DateTime<Utc>,
	measurement_ms: u64,
	source_dev: u64,
	source_ino: u64,
	source_len: u64,
	allocated_bytes: u64,
	remaining_reserved_bytes: u64,
	paths: Vec<Value>,
}
impl FilesystemSample {
	fn age(&self) -> Option<Duration> {
		(Utc::now() - self.completed_at).to_std().ok()
	}
	fn reusable(&self, digest: &str, source: &fs::Metadata) -> bool {
		self.config_digest == digest
			&& self.source_dev == source.dev()
			&& self.source_ino == source.ino()
			&& self.source_len <= source.len()
			&& self.age().is_some_and(|age| age < SAMPLE_INTERVAL)
	}
}

// A single cross-process walk, reusable only within the existing 30-second
// admission interval. PostgreSQL is sampled afresh on every call. This avoids
// capture, worker and import competing to stat the same retained queue files.
// Explicit storage-report bypasses reuse. No individual file sizes are cached.
#[cfg(test)]
fn shared_filesystem_report(root: &Path, config: &Config) -> Result<FilesystemSample> {
	shared_filesystem_report_until(root, config, Instant::now() + AUDIT_TIMEOUT)
}
fn shared_filesystem_report_until(
	root: &Path,
	config: &Config,
	deadline: Instant,
) -> Result<FilesystemSample> {
	let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(config)?));
	let cache = root.join("filesystem-budget-sample.json");
	let lock_path = root.join("filesystem-budget.lock");
	if lock_path.exists() {
		ensure!(
			!fs::symlink_metadata(&lock_path)?.file_type().is_symlink(),
			"budget lock must not be a symlink"
		);
	}
	let lock = fs::OpenOptions::new()
		.create(true)
		.truncate(false)
		.read(true)
		.write(true)
		.open(lock_path)?;
	loop {
		check_deadline(Some(deadline))?;
		match lock.try_lock_exclusive() {
			Ok(()) => break,
			Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
				ensure!(Instant::now() < deadline, "filesystem audit lock timed out");
				std::thread::sleep(Duration::from_millis(50));
			}
			Err(e) => return Err(e).context("filesystem audit lock"),
		}
	}
	let source = source_state(root, config)?;
	if cache.exists() {
		ensure!(
			!fs::symlink_metadata(&cache)?.file_type().is_symlink(),
			"budget sample must not be a symlink"
		);
		// A missing/corrupt/interrupted cache is never admission evidence; do a
		// full scan. Atomic publication prevents reading half a new sample.
		if let Ok(sample) = storage::load::<FilesystemSample>(&cache)
			&& sample.reusable(&digest, &source)
		{
			return Ok(sample);
		}
	}
	let started = Instant::now();
	let (allocated_bytes, remaining_reserved_bytes, paths) =
		filesystem_report_until(root, config, Some(deadline))?;
	let sample = FilesystemSample {
		config_digest: digest,
		completed_at: Utc::now(),
		measurement_ms: u64::try_from(started.elapsed().as_millis())?,
		source_dev: source.dev(),
		source_ino: source.ino(),
		source_len: source.len(),
		allocated_bytes,
		remaining_reserved_bytes,
		paths,
	};
	storage::atomic(&cache, &sample)?;
	Ok(sample)
}
fn disk_only_report(root: &Path, limit: &StorageLimit) -> Result<Value> {
	limit.check_floor(root)?;
	Ok(
		json!({"admitted":true,"budget_mode":limit.mode(),"hard_budget_bytes":limit.ceiling_bytes,"disk_reserve_bytes":limit.disk_floor.as_ref().map(|floor| floor.reserve_bytes)}),
	)
}

async fn open_report(root: &Path, url: Option<&str>, deadline: Option<Instant>) -> Result<Value> {
	let limit = StorageLimit::load(root)?;
	if limit.disk_floor.is_some() && !ledger_configured(root)? {
		return disk_only_report(root, &limit);
	}
	report_inner(
		root,
		&mut crate::db(url).await?,
		deadline.is_some(),
		deadline,
	)
	.await
}

// The filesystem walk and PostgreSQL query run off the capture reader's executor.
pub async fn background_check(root: &Path, url: Option<&str>) -> Result<Value> {
	let root = root.to_path_buf();
	let url = url.map(str::to_owned);
	let handle = tokio::runtime::Handle::current();
	let deadline = Instant::now() + AUDIT_TIMEOUT;
	let r = tokio::time::timeout(
		// A full physical-allocation audit includes every retained queue file.
		// Hundreds of thousands of durable records can exceed a short query
		// deadline during concurrent import. Keep the cap unchanged and give the
		// background-only audit its own bounded operational deadline.
		AUDIT_TIMEOUT,
		tokio::task::spawn_blocking(move || {
			handle.block_on(async {
				tokio::time::timeout(AUDIT_TIMEOUT, async {
					open_report(&root, url.as_deref(), Some(deadline)).await
				})
				.await
				.context("combined budget operation timed out")?
			})
		}),
	)
	.await
	.context("combined budget check timed out")???;
	ensure!(
		r["admitted"] == true,
		"RESOURCE STOP: combined storage budget refused: {r}"
	);
	Ok(r)
}
pub async fn report(root: &Path, url: Option<&str>) -> Result<Value> {
	open_report(root, url, None).await
}
async fn admission_report(root: &Path, db: &mut PgConnection) -> Result<Value> {
	let deadline = Instant::now() + AUDIT_TIMEOUT;
	tokio::time::timeout(AUDIT_TIMEOUT, report_inner(root, db, true, Some(deadline)))
		.await
		.context("combined budget operation timed out")?
}
async fn report_inner(
	root: &Path,
	db: &mut PgConnection,
	shared: bool,
	deadline: Option<Instant>,
) -> Result<Value> {
	let started = Instant::now();
	if ledger_configured(root)? {
		return ledger::report(root, db).await;
	}
	let config: Config = storage::load(&root.join(CONFIG_FILE))
		.context("initialize import budget or configure-budget with the pinned full manifest")?;
	config.limit.validate()?;
	if config.limit.disk_floor.is_some() {
		return disk_only_report(root, &config.limit);
	}
	let shared = shared && config.full_manifest.kind == "full";
	loop {
		check_deadline(deadline)?;
		let filesystem_started = Instant::now();
		let (filesystem, remaining, paths, completed_at, scan_ms) = if shared {
			let sample = shared_filesystem_report_until(
				root,
				&config,
				deadline.context("missing admission deadline")?,
			)?;
			(
				sample.allocated_bytes,
				sample.remaining_reserved_bytes,
				sample.paths,
				Some(sample.completed_at),
				u128::from(sample.measurement_ms),
			)
		} else {
			let (bytes, remaining, paths) = filesystem_report(root, &config)?;
			(
				bytes,
				remaining,
				paths,
				None,
				filesystem_started.elapsed().as_millis(),
			)
		};
		let filesystem_ms = filesystem_started.elapsed().as_millis();
		// Filesystem walks and lock waits can be long. Sample PostgreSQL AFTER
		// them, immediately before deciding admission, rather than admitting on
		// relation sizes captured before concurrent replay/import grew the DB.
		let postgres_started = Instant::now();
		let rows = sqlx::query("SELECT c.oid::bigint AS oid,n.nspname||'.'||c.relname AS relname,pg_relation_size(c.oid)::bigint AS main,pg_table_size(c.oid)::bigint AS table_bytes,pg_indexes_size(c.oid)::bigint AS indexes FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname IN ('galaxy','edda_galaxy','edda_galaxy_v1','edda_market') AND c.relkind IN ('r','m') ORDER BY n.nspname,c.relname").fetch_all(&mut *db).await?;
		let postgres_ms = postgres_started.elapsed().as_millis();
		let sample_age = completed_at
			.map(|at| (Utc::now() - at).to_std())
			.transpose()
			.context("filesystem sample time is in the future")?;
		if sample_age.is_some_and(|age| age >= SAMPLE_INTERVAL) {
			// A slow database query must not extend the reuse window. Refresh the
			// expired filesystem sample and then query DB sizes again, under the
			// same deadline; do not publish/admit a stale aggregate.
			continue;
		}
		let sample_age_ms = sample_age.map_or(0, |age| age.as_millis());
		let mut relations = Vec::new();
		let mut main = 0u64;
		let mut tables = 0u64;
		let mut indexes = 0u64;
		for row in rows {
			let m = u64::try_from(row.get::<i64, _>("main"))?;
			let t = u64::try_from(row.get::<i64, _>("table_bytes"))?;
			let i = u64::try_from(row.get::<i64, _>("indexes"))?;
			main += m;
			tables += t;
			indexes += i;
			relations.push(json!({"name":row.get::<String,_>("relname"),"main_bytes":m,"table_including_toast_bytes":t,"indexes_bytes":i,"total_bytes":t+i}));
		}
		let total = totals(
			&config.limit,
			config.full_manifest.bytes,
			[filesystem, remaining, tables, indexes, config.margin_bytes],
		)?;
		return Ok(
			json!({"anchor_manifest":config.full_manifest.id(),"anchor_kind":config.full_manifest.kind,"full_compressed_bytes":(config.full_manifest.kind == "full").then_some(config.full_manifest.bytes),"budget_mode":config.limit.mode(),"hard_budget_bytes":config.limit.ceiling_bytes,"main_bytes":main,"tables_including_toast_bytes":tables,"indexes_bytes":indexes,"schema_total_bytes":tables+indexes,"relations":relations,"filesystem_paths":paths,"filesystem_allocated_bytes":filesystem,"source_remaining_reserved_bytes":remaining,"margin_bytes":config.margin_bytes,"accounted_total_bytes":total,"headroom_bytes":config.limit.ceiling_bytes.map(|ceiling| ceiling.saturating_sub(total)),"admitted":config.limit.admits(total),"measurement_ms":started.elapsed().as_millis(),"postgres_measurement_ms":postgres_ms,"filesystem_measurement_ms":filesystem_ms,"filesystem_scan_ms":scan_ms,"filesystem_sample_age_ms":sample_age_ms,"filesystem_shared":shared,"measurement":"main is a subset of table bytes; TOAST includes its index; ordinary indexes added once. Explicit paths must cover external sources, queues, staging and WAL; exclude PostgreSQL relation files already counted. Concurrent writes may change sampled usage. Admission shares one filesystem measurement for up to 30 seconds after completion; explicit storage-report always scans afresh."}),
		);
	}
}
// Capture may continue while a background audit runs. Its previous admission
// expires independently, even if the audit blocks or a replacement is malformed.
pub async fn refresh_before_expiry(
	expires: Option<tokio::time::Instant>,
	refresh: impl std::future::Future<Output = Result<Value>>,
) -> Result<Value> {
	match expires {
		Some(deadline) => tokio::time::timeout_at(deadline, refresh)
			.await
			.context("previous measured admission expired during refresh")?,
		None => refresh.await,
	}
}

pub struct Monitor {
	root: PathBuf,
	next: Instant,
	measured_mode: bool,
	#[cfg(test)]
	pub(crate) sample_interval: Duration,
	limit: StorageLimit,
}
impl Monitor {
	pub fn load(root: &Path) -> Result<Self> {
		let measured_mode = ledger_configured(root)?;
		let limit = if measured_mode {
			StorageLimit::load(root)?
		} else {
			let config: Config =
				storage::load(&root.join(CONFIG_FILE)).context("configure-budget required")?;
			config.limit
		};
		limit.validate()?;
		Ok(Self {
			root: root.into(),
			next: Instant::now(),
			measured_mode,
			#[cfg(test)]
			sample_interval: SAMPLE_INTERVAL,
			limit,
		})
	}
	/// Only checks the binding, disk space floor and deadline. Safe between chunks under database locks.
	pub fn sample_due(&self) -> Result<bool> {
		ensure!(
			ledger_configured(&self.root)? == self.measured_mode,
			"budget mode changed; explicit operator restart required"
		);
		self.limit.check_floor(&self.root)?;
		Ok(Instant::now() >= self.next)
	}
	pub async fn check(&mut self, db: &mut PgConnection) -> Result<()> {
		if !self.sample_due()? {
			return Ok(());
		}
		let r = admission_report(&self.root, db).await?;
		ensure!(
			r["budget_mode"] == self.limit.mode(),
			"budget mode changed; explicit operator restart required"
		);
		ensure!(
			r["admitted"] == true,
			"RESOURCE STOP: overall galaxy storage budget exceeded: {r}"
		);
		#[cfg(not(test))]
		let sample_interval = SAMPLE_INTERVAL;
		#[cfg(test)]
		let sample_interval = self.sample_interval;
		self.next = Instant::now() + next_delay(&r, sample_interval);
		Ok(())
	}
}
#[cfg(test)]
pub(crate) mod tests {
	use super::*;
	use sqlx::Connection;
	#[test]
	fn default_budget_preserves_legacy_configs_and_ceiling() -> Result<()> {
		let root = tempfile::tempdir()?;
		let a = anchor(118_495_356_573);
		let legacy = json!({"full_manifest":a,"include_paths":[],"margin_bytes":0,"source":null});
		storage::atomic(&root.path().join(CONFIG_FILE), &legacy)?;
		let config: Config = storage::load(&root.path().join(CONFIG_FILE))?;
		let limit = StorageLimit::load(root.path())?;
		assert_eq!(config.limit.ceiling_bytes, Some(236_990_713_146));
		assert_eq!(limit.ceiling_bytes, config.limit.ceiling_bytes);
		assert_eq!(serde_json::to_value(&config)?, legacy);

		let margin = 20 * 1024 * 1024 * 1024;
		for bytes in [1, a.bytes, 190_000_000_000] {
			let charges = [OVERALL_CEILING_BYTES - margin - 30, 10, 10, 10, margin];
			assert!(limit.admits(totals(&limit, bytes, charges)?));
			let over = [charges[0] + 1, 10, 10, 10, margin];
			assert!(!limit.admits(totals(&limit, bytes, over)?));
		}
		assert!(totals(&limit, OVERALL_CEILING_BYTES + 1, [0; 5]).is_err());
		assert!(totals(&limit, 0, [0; 5]).is_err());
		assert!(totals(&limit, 1, [u64::MAX, 1, 0, 0, 0]).is_err());
		Ok(())
	}

	#[test]
	fn configured_ceiling_admits_above_237_gb() -> Result<()> {
		let root = tempfile::tempdir()?;
		let limit = StorageLimit {
			ceiling_bytes: Some(300_000_000_000),
			disk_floor: None,
		};
		configure(
			root.path(),
			&anchor(120_000_000_000),
			vec![],
			0,
			None,
			limit,
		)?;
		let limit = StorageLimit::load(root.path())?;
		assert!(limit.admits(totals(
			&limit,
			120_000_000_000,
			[240_000_000_000, 0, 0, 0, 0]
		)?));
		assert!(!limit.admits(300_000_000_001));
		Ok(())
	}

	#[tokio::test]
	#[ignore = "explicit owned PostgreSQL fixed ceiling/three-schema accounting proof; 256 MiB/120 seconds"]
	async fn fixed_ceiling_and_all_galaxy_schemas() -> Result<()> {
		tokio::time::timeout(Duration::from_secs(120),async {
			let mut pg=edda_test_support::IsolatedPostgres::start().await?;
			let database=pg.create_database().await?;
			let mut db=database.connect().await?;
			edda_galaxy::tiered::migrate_tiered(&mut db).await?;
			let root=pg.root().join("spool"); fs::create_dir(&root)?;
			let source=root.join("source.part"); fs::write(&source,[0u8])?;
			for bytes in [118_495_356_573,190_000_000_000] {
				configure(&root,&anchor(bytes),vec![],20*1024*1024*1024,Some(source.clone()), StorageLimit::default())?;
				let r=report_inner(&root,&mut db,false,None).await?;
				assert_eq!(r["hard_budget_bytes"],236_990_713_146u64);
				assert_eq!(r["source_remaining_reserved_bytes"],bytes-1);
				let names=r["relations"].as_array().unwrap().iter().filter_map(|x|x["name"].as_str()).collect::<Vec<_>>();
				for name in ["edda_galaxy.entity","edda_galaxy_v1.system_index","edda_market.observation"] {assert!(names.contains(&name));}
				let expected:i64=sqlx::query_scalar("SELECT sum(pg_total_relation_size(c.oid))::bigint FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname IN ('galaxy','edda_galaxy','edda_galaxy_v1','edda_market') AND c.relkind IN('r','m')").fetch_one(&mut db).await?;
				assert_eq!(r["schema_total_bytes"],expected);
			}
			configure(&root,&anchor(118_495_356_573),vec![],OVERALL_CEILING_BYTES,Some(source), StorageLimit::default())?;
			assert_eq!(report_inner(&root,&mut db,false,None).await?["admitted"],false);
			pg.assert_storage_bound()?;
			println!("{}",json!({"proof":"fixed_legacy_budget","ceiling_independent_of_source_anchor":true,"legacy_v1_market_relations_charged":true,"over_ceiling_refused":true,"cluster_allocated_bytes":pg.allocated_footprint_bytes()?})); db.close().await?; pg.stop().await?;
			Ok::<_,anyhow::Error>(())
		}).await??;
		Ok(())
	}
	pub(crate) fn anchor(bytes: u64) -> Artifact {
		Artifact {
			url: "https://example.invalid/full.gz".into(),
			bytes,
			sha256: None,
			etag: "\"pin\"".into(),
			encoding: "gzip".into(),
			kind: "full".into(),
			coverage_start: chrono::DateTime::UNIX_EPOCH,
			coverage_end: chrono::DateTime::UNIX_EPOCH,
		}
	}
	#[test]
	fn partial_source_reservation_and_adopted_hardlink() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path().join("sync");
		fs::create_dir(&root)?;
		let source = d.path().join("full.gz.part");
		fs::write(&source, vec![1u8; 4096])?;
		let a = anchor(16384);
		assert!(
			configure(
				&root,
				&a,
				vec![],
				0,
				Some(source.clone()),
				StorageLimit::default()
			)
			.is_err()
		);
		configure(
			&root,
			&a,
			vec![d.path().into()],
			0,
			Some(source.clone()),
			StorageLimit::default(),
		)?;
		let c: Config = storage::load(&root.join(CONFIG_FILE))?;
		let (allocated_before, remaining, _) = filesystem_report(&root, &c)?;
		assert_eq!(remaining, 12288);
		fs::hard_link(&source, root.join("adopted"))?;
		let (allocated_after, r, _) = filesystem_report(&root, &c)?;
		assert_eq!(r, remaining);
		// Directory allocation can change but the file's blocks are charged once.
		assert_eq!(
			allocated_before - fs::metadata(&root)?.blocks() * 512,
			allocated_after - fs::metadata(&root)?.blocks() * 512
		);
		fs::OpenOptions::new()
			.write(true)
			.open(&source)?
			.set_len(a.bytes)?;
		assert_eq!(filesystem_report(&root, &c)?.1, 0);
		fs::OpenOptions::new()
			.write(true)
			.open(&source)?
			.set_len(a.bytes + 1)?;
		assert!(filesystem_report(&root, &c).is_err());
		fs::remove_file(&source)?;
		fs::write(&source, [0])?;
		assert!(filesystem_report(&root, &c).is_err());
		Ok(())
	}
	#[test]
	fn complete_artifact_fallback_refuses_wrong_size() -> Result<()> {
		let d = tempfile::tempdir()?;
		let a = anchor(4096);
		fs::create_dir(d.path().join("artifacts"))?;
		let source = d
			.path()
			.join("artifacts")
			.join(format!("{}.artifact", a.id()));
		fs::write(&source, vec![0; 4096])?;
		configure(d.path(), &a, vec![], 0, None, StorageLimit::default())?;
		let c = storage::load(&d.path().join(CONFIG_FILE))?;
		assert_eq!(filesystem_report(d.path(), &c)?.1, 0);
		fs::write(&source, [0])?;
		assert!(filesystem_report(d.path(), &c).is_err());
		Ok(())
	}

	#[test]
	fn overlapping_paths_and_hardlinks_count_once() -> Result<()> {
		let d = tempfile::tempdir()?;
		fs::write(d.path().join("source"), vec![1u8; 10000])?;
		fs::hard_link(d.path().join("source"), d.path().join("adopted"))?;
		let mut seen = HashSet::new();
		let n = allocated(d.path(), &mut seen)?;
		assert!(n >= 10000);
		assert_eq!(allocated(&d.path().join("source"), &mut seen)?, 0);
		assert_eq!(
			n,
			fs::metadata(d.path())?.blocks() * 512
				+ fs::metadata(d.path().join("source"))?.blocks() * 512
		);
		Ok(())
	}

	#[test]
	fn shared_sample_serializes_walks_and_invalidates_expiry_config_and_source() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		let source = root.join("full.gz.part");
		fs::write(&source, vec![0u8; 4096])?;
		configure(
			root,
			&anchor(1024 * 1024),
			vec![],
			123,
			Some(source.clone()),
			StorageLimit::default(),
		)?;
		let first = std::thread::scope(|scope| -> Result<Vec<FilesystemSample>> {
			let handles: Vec<_> = (0..6)
				.map(|_| {
					scope.spawn(|| -> Result<FilesystemSample> {
						let config: Config = storage::load(&root.join(CONFIG_FILE))?;
						shared_filesystem_report(root, &config)
					})
				})
				.collect();
			handles.into_iter().map(|h| h.join().unwrap()).collect()
		})?;
		for sample in &first[1..] {
			assert_eq!(sample.completed_at, first[0].completed_at);
			assert_eq!(sample.allocated_bytes, first[0].allocated_bytes);
		}
		let config: Config = storage::load(&root.join(CONFIG_FILE))?;
		let cache = root.join("filesystem-budget-sample.json");
		let mut old: FilesystemSample = storage::load(&cache)?;
		old.completed_at = Utc::now() - chrono::Duration::seconds(31);
		storage::atomic(&cache, &old)?;
		let refreshed = shared_filesystem_report(root, &config)?;
		assert!(refreshed.completed_at > old.completed_at);
		old.completed_at = Utc::now() + chrono::Duration::seconds(60);
		storage::atomic(&cache, &old)?;
		assert!(shared_filesystem_report(root, &config)?.completed_at < old.completed_at);
		configure(
			root,
			&anchor(1024 * 1024),
			vec![],
			456,
			Some(source.clone()),
			StorageLimit::default(),
		)?;
		let changed: Config = storage::load(&root.join(CONFIG_FILE))?;
		assert_ne!(
			shared_filesystem_report(root, &changed)?.config_digest,
			refreshed.config_digest
		);
		fs::OpenOptions::new()
			.write(true)
			.open(&source)?
			.set_len(1024 * 1024 + 1)?;
		assert!(shared_filesystem_report(root, &changed).is_err());
		// Create the replacement before the old file goes away, so it cannot
		// reuse the freed inode number (ext4 does; APFS does not).
		let replacement = source.with_extension("replacement");
		fs::write(&replacement, [0u8])?;
		fs::rename(&replacement, &source)?;
		assert!(shared_filesystem_report(root, &changed).is_err());
		Ok(())
	}

	#[test]
	fn audit_deadline_and_sample_age_bound_the_next_check() -> Result<()> {
		let d = tempfile::tempdir()?;
		assert!(allocated_until(d.path(), &mut HashSet::new(), Some(Instant::now())).is_err());
		let source = d.path().join("full.gz.part");
		fs::write(&source, [0u8])?;
		configure(
			d.path(),
			&anchor(4096),
			vec![],
			0,
			Some(source),
			StorageLimit::default(),
		)?;
		let config: Config = storage::load(&d.path().join(CONFIG_FILE))?;
		let _held_lock = storage::lock(d.path(), "filesystem-budget.lock")?;
		assert!(
			shared_filesystem_report_until(
				d.path(),
				&config,
				Instant::now() + Duration::from_millis(1)
			)
			.is_err()
		);
		assert_eq!(
			next_delay(&json!({"filesystem_sample_age_ms":29000}), SAMPLE_INTERVAL),
			Duration::from_secs(1)
		);
		assert_eq!(
			next_delay(&json!({"filesystem_sample_age_ms":31000}), SAMPLE_INTERVAL),
			Duration::ZERO
		);
		Ok(())
	}
}
