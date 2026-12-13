//! Explicit metadata-only ledger producer. No adoption, import, grants or activation.
use crate::storage_limit::StorageLimit;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, TimeDelta};
use clap::Parser;
use edda_galaxy::tiered::markets::{self, VerifiedCharges};
#[cfg(test)]
use edda_galaxy_contract::OVERALL_CEILING_BYTES;
use edda_galaxy_contract::{MARKET_BUDGET_BYTES, MARKET_IN_FLIGHT_BYTES};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
	collections::BTreeSet,
	fs::{self, File, OpenOptions},
	io::Write,
	os::unix::fs::OpenOptionsExt,
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::{Duration, Instant},
};
#[path = "ledger/inventory.rs"]
mod inventory;
use inventory::{Category, Root};
const MARGIN: u64 = 20 * 1024 * 1024 * 1024;
const MAX_OUTPUT: usize = 1024 * 1024;
#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);
impl Cancel {
	pub fn cancel(&self) {
		self.0.store(true, Ordering::Relaxed);
	}
	pub fn check(&self) -> Result<()> {
		ensure!(!self.0.load(Ordering::Relaxed), "ledger cancelled");
		Ok(())
	}
}
pub struct Guard {
	pub cancel: Cancel,
	pub deadline: Instant,
	pub max_entries: u64,
}
impl Guard {
	fn check(&self) -> Result<()> {
		self.cancel.check()?;
		ensure!(
			Instant::now() < self.deadline,
			"ledger traversal/publication deadline elapsed"
		);
		Ok(())
	}
}
fn add(total: &mut u64, n: u64) -> Result<()> {
	*total = total.checked_add(n).context("allocation overflow")?;
	Ok(())
}
#[derive(Parser)]
#[command(about = "Explicit metadata-only external allocation ledger; never starts services")]
#[expect(
	clippy::struct_excessive_bools,
	reason = "independent CLI flags retain their established names and combinations"
)]
pub struct Args {
	#[arg(long, hide_env_values = true)]
	pub database_url: String,
	/// Use the sync root's configured overall ceiling and disk reserve.
	#[arg(long)]
	pub sync_root: Option<PathBuf>,
	#[arg(long, required = true)]
	pub overall_root: Vec<PathBuf>,
	#[arg(long, required = true)]
	pub source_root: Vec<PathBuf>,
	#[arg(
		long,
		required_unless_present = "no_latest",
		conflicts_with = "no_latest"
	)]
	pub latest_root: Vec<PathBuf>,
	#[arg(long)]
	pub no_latest: bool,
	#[arg(
		long,
		required_unless_present = "no_history",
		conflicts_with = "no_history"
	)]
	pub history_root: Vec<PathBuf>,
	#[arg(long)]
	pub no_history: bool,
	#[arg(
		long,
		required_unless_present = "no_staging",
		conflicts_with = "no_staging"
	)]
	pub staging_root: Vec<PathBuf>,
	/// Explicitly no external staging roots; PG temp/directories and physical delta still count.
	#[arg(long)]
	pub no_staging: bool,
	#[arg(
		long,
		required_unless_present = "no_backups",
		conflicts_with = "no_backups"
	)]
	pub backup_root: Vec<PathBuf>,
	#[arg(long)]
	pub no_backups: bool,
	#[arg(long)]
	pub remaining_download_bytes: u64,
	#[arg(long)]
	pub output: PathBuf,
	#[arg(long)]
	pub max_entries: u64,
	#[arg(long)]
	pub scan_seconds: u64,
	#[arg(long)]
	pub freshness_seconds: u64,
	/// Aggregate stdout allowance across all requested runs; strict charges also bounded.
	#[arg(long)]
	pub report_bound: usize,
	#[arg(long, default_value_t = 0)]
	pub interval_seconds: u64,
	/// Finite refresh count; interval operation exits on SIGINT/SIGTERM, never installs a daemon.
	#[arg(long, default_value_t = 1)]
	pub runs: u32,
}
impl Args {
	fn validate(&self) -> Result<()> {
		let roots = [
			&self.overall_root,
			&self.source_root,
			&self.latest_root,
			&self.history_root,
			&self.staging_root,
			&self.backup_root,
		]
		.iter()
		.map(|r| r.len() as u64)
		.sum::<u64>();
		ensure!(
			roots <= self.max_entries,
			"declared root count exceeds entry allowance"
		);
		ensure!(
			!self.overall_root.is_empty() && !self.source_root.is_empty(),
			"explicit overall/source roots required"
		);
		for (roots, none) in [
			(&self.latest_root, self.no_latest),
			(&self.history_root, self.no_history),
			(&self.staging_root, self.no_staging),
			(&self.backup_root, self.no_backups),
		] {
			ensure!(
				roots.is_empty() == none,
				"declare each market category explicitly, including empty categories"
			);
		}
		ensure!(
			(1..=1_000_000).contains(&self.max_entries)
				&& (1..=60).contains(&self.freshness_seconds)
				&& (1..=self.freshness_seconds).contains(&self.scan_seconds),
			"entry/runtime/freshness bound invalid"
		);
		ensure!(
			(1024..=MAX_OUTPUT).contains(&self.report_bound),
			"report allowance must be 1024..=1048576"
		);
		ensure!(
			(self.interval_seconds == 0 && self.runs == 1)
				|| ((1..=3600).contains(&self.interval_seconds) && (2..=128).contains(&self.runs)),
			"interval mode requires 2..=128 runs and 1..=3600 seconds"
		);
		Ok(())
	}
	fn roots(&self) -> Result<Vec<Root>> {
		let mut roots = Vec::new();
		for (paths, category) in [
			(&self.overall_root, Category::Overall),
			(&self.source_root, Category::Overall),
			(&self.latest_root, Category::History),
			(&self.history_root, Category::History),
			(&self.staging_root, Category::Staging),
			(&self.backup_root, Category::Backup),
		] {
			for path in paths {
				roots.push(Root {
					path: path.clone(),
					category,
					postgres: false,
				});
			}
		}
		inventory::canonical_roots(&roots)
	}
}
#[derive(Serialize)]
pub struct Computed {
	pub charges: VerifiedCharges,
	pub audit: Value,
}
#[cfg(test)]
fn calculate(
	a: &inventory::Allocation,
	sql_before: u64,
	sql_after: u64,
	reservation: u64,
	free: u64,
	start: &str,
	valid_until: &str,
) -> Result<Computed> {
	calculate_with_context(
		a,
		sql_before,
		sql_after,
		Reservations {
			remaining_download: reservation,
			context_prepaid: Some(0),
			limit: &StorageLimit::default(),
		},
		free,
		start,
		valid_until,
	)
}
/// Arithmetic inputs only, never an allocation or ownership capability.
#[derive(Clone, Copy)]
struct Reservations<'a> {
	limit: &'a StorageLimit,
	remaining_download: u64,
	/// Disjoint non-filesystem prepayment; unknown must never mean zero.
	context_prepaid: Option<u64>,
}
fn calculate_with_context(
	a: &inventory::Allocation,
	sql_before: u64,
	sql_after: u64,
	reservations: Reservations<'_>,
	free: u64,
	start: &str,
	valid_until: &str,
) -> Result<Computed> {
	let reservation = reservations.remaining_download;
	let context_prepaid = reservations
		.context_prepaid
		.context("unknown context prepayment")?;
	let sql_low = sql_before.min(sql_after);
	let sql_high = sql_before.max(sql_after);
	let delta = a.physical_market_d.saturating_sub(sql_low);
	let mut staging = a.staging;
	add(&mut staging, delta)?;
	add(&mut staging, context_prepaid)?;
	let mut other = a
		.filesystem_f
		.checked_sub(a.physical_market_d)
		.and_then(|n| n.checked_sub(a.external_market_e))
		.context("invalid F-D-E partition")?;
	add(&mut other, reservation)?;
	add(&mut other, MARGIN)?;
	let mut market = sql_high;
	for n in [a.history, a.backup, staging, MARKET_IN_FLIGHT_BYTES] {
		add(&mut market, n)?;
	}
	ensure!(
		market <= MARKET_BUDGET_BYTES,
		"market cap or 64 MiB reserve exhausted"
	);
	let mut overall = other;
	add(&mut overall, market)?;
	ensure!(
		reservations.limit.admits(overall),
		"RESOURCE STOP: overall cap exhausted (budget_mode={}, hard_budget_bytes={})",
		reservations.limit.mode(),
		json!(reservations.limit.ceiling_bytes)
	);
	ensure!(
		free >= MARGIN + MARKET_IN_FLIGHT_BYTES,
		"free space cannot cover margin/reserve"
	);
	let mut computed = Computed {
		charges: VerifiedCharges {
			measured_at: start.into(),
			valid_until: valid_until.into(),
			latest_history_bytes: Some(a.history),
			staging_bytes: Some(staging),
			backup_bytes: Some(a.backup),
			overall_other_bytes: Some(other),
			free_bytes: Some(free),
		},
		audit: json!({
			"allocation":a,"sql_market_before":sql_before,"sql_market_after":sql_after,"sql_guard_min":sql_low,"sql_cap_check_max":sql_high,"physical_minus_sql_delta":delta,
			"remaining_download_reservation":reservation,"overall_margin":MARGIN,"market_in_flight_reserve":MARKET_IN_FLIGHT_BYTES,"market_cap":MARKET_BUDGET_BYTES,"overall_cap":reservations.limit.ceiling_bytes,
			"formula":"overall_other=F-D-E+remaining_download_reservation+20GiB; staging=external_staging+max(D-min(SQL_before,SQL_after),0)",
			"alias_priority":"physical market relation files (D) before external allocation (E); external aliases: backup > latest/history > staging; every inode once overall and once in market allocation",
			"risks":"periodic admission, not a coherent filesystem snapshot or absolute quota; producer publication lock does not bind other writers; concurrent growth, WAL and in-flight writes remain risks"
		}),
	};
	if context_prepaid != 0 {
		computed.audit["context_prepaid_reservation"] = json!(context_prepaid);
		computed.audit["staging_components"] = json!({"physical_external":a.staging,"physical_minus_sql_delta":delta,"non_filesystem_context":context_prepaid});
		computed.audit["formula"] = json!(
			"overall_other=F-D-E+remaining_download_reservation+20GiB; staging=external_staging+max(D-min(SQL_before,SQL_after),0)+context_prepaid"
		);
	}
	Ok(computed)
}
async fn db_clock(db: &mut PgConnection) -> Result<String> {
	Ok(sqlx::query_scalar(
		"SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')||'000Z'",
	)
	.fetch_one(db)
	.await?)
}
struct Catalog {
	roots: Vec<Root>,
	relations: BTreeSet<PathBuf>,
	data: PathBuf,
}
fn storage_roots(data: &Path, spaces: Vec<String>) -> Result<Vec<Root>> {
	let mut roots = vec![Root {
		path: data.into(),
		category: Category::Overall,
		postgres: true,
	}];
	let wal = fs::canonicalize(data.join("pg_wal")).context("WAL target missing")?;
	ensure!(wal.is_dir(), "WAL target is not a directory");
	roots.push(Root {
		path: wal,
		category: Category::Overall,
		postgres: true,
	});
	for space in spaces.into_iter().filter(|s| !s.is_empty()) {
		let path = fs::canonicalize(space)?;
		ensure!(path.is_dir(), "tablespace target is not a directory");
		roots.push(Root {
			path,
			category: Category::Overall,
			postgres: true,
		});
	}
	Ok(roots)
}

async fn catalog(db: &mut PgConnection, limit: u64) -> Result<Catalog> {
	let (local, data): (bool, String) =
		sqlx::query_as("SELECT inet_server_addr() IS NULL,current_setting('data_directory')")
			.fetch_one(&mut *db)
			.await?;
	ensure!(
		local,
		"filesystem ledger requires a local Unix-socket database connection"
	);
	let data = fs::canonicalize(data)?;
	ensure!(data.is_dir(), "database data directory missing");
	let spaces: Vec<String> = sqlx::query_scalar(
		"SELECT pg_tablespace_location(oid) FROM pg_tablespace ORDER BY oid LIMIT $1",
	)
	.bind(i64::try_from(limit + 1)?)
	.fetch_all(&mut *db)
	.await?;
	ensure!(
		spaces.len() as u64 <= limit,
		"tablespace inventory exceeds entry bound"
	);
	let roots = storage_roots(&data, spaces)?;
	let files:Vec<String>=sqlx::query_scalar("WITH owned AS (SELECT c.oid,c.reltoastrelid FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_market' AND c.relkind='r'), files AS (SELECT oid FROM owned UNION SELECT i.indexrelid FROM owned o JOIN pg_index i ON i.indrelid=o.oid UNION SELECT reltoastrelid FROM owned WHERE reltoastrelid<>0 UNION SELECT i.indexrelid FROM owned o JOIN pg_index i ON i.indrelid=o.reltoastrelid) SELECT pg_relation_filepath(oid) FROM files ORDER BY 1 LIMIT $1").bind(i64::try_from(limit+1)?).fetch_all(db).await?;
	ensure!(
		!files.is_empty() && files.len() as u64 <= limit,
		"unknown or excessive SQL market inventory"
	);
	let mut relations = BTreeSet::new();
	for file in files {
		let path = Path::new(&file);
		ensure!(
			path.components()
				.all(|c| matches!(c, std::path::Component::Normal(_))),
			"unexpected PostgreSQL relation path"
		);
		let parent = fs::canonicalize(
			data.join(path)
				.parent()
				.context("relation parent missing")?,
		)?;
		ensure!(
			roots.iter().any(|r| parent.starts_with(&r.path)),
			"unaccounted relation tablespace"
		);
		relations.insert(parent.join(path.file_name().context("relation filename missing")?));
	}
	Ok(Catalog {
		roots,
		relations,
		data,
	})
}
fn fresh(start: &str, until: &str, now: &str, guard: &Guard) -> Result<()> {
	guard.check()?;
	ensure!(
		start <= now && now < until,
		"database clock rolled back or publication is stale"
	);
	Ok(())
}
fn free_space(roots: &[Root], guard: &Guard) -> Result<u64> {
	let mut free = u64::MAX;
	for root in roots {
		guard.check()?;
		free = free.min(fs2::available_space(&root.path)?);
	}
	ensure!(free != u64::MAX, "unknown filesystem free space");
	Ok(free)
}
pub async fn measure(
	db: &mut PgConnection,
	args: &Args,
	cancel: Cancel,
) -> Result<(Computed, Guard)> {
	args.validate()?;
	cancel.check()?;
	let limit = if let Some(root) = &args.sync_root {
		let limit = StorageLimit::load(root)?;
		limit.check_floor(root)?;
		limit
	} else {
		StorageLimit::default()
	};
	// Conservative local deadline starts BEFORE the server clock round trip.
	let began = Instant::now();
	let start = db_clock(db).await?;
	let start_time = DateTime::parse_from_rfc3339(&start)?;
	let until = (start_time + TimeDelta::seconds(i64::try_from(args.freshness_seconds)?))
		.to_rfc3339_opts(SecondsFormat::Nanos, true);
	let guard = Guard {
		cancel,
		deadline: began + Duration::from_secs(args.scan_seconds),
		max_entries: args.max_entries,
	};
	guard.check()?;
	edda_galaxy::tiered::audit_tiered(db).await?;
	let before = catalog(db, args.max_entries).await?;
	let sql_before = markets::allocated_bytes(db).await?;
	let mut roots = args.roots()?;
	roots.extend(before.roots.clone());
	let free_before = free_space(&roots, &guard)?;
	let walk_roots = roots.clone();
	let walk_guard = Guard {
		cancel: guard.cancel.clone(),
		deadline: guard.deadline,
		max_entries: guard.max_entries,
	};
	let inventory =
		tokio::task::spawn_blocking(move || inventory::walk(&walk_roots, &walk_guard)).await??;
	guard.check()?;
	let sql_after = markets::allocated_bytes(db).await?;
	let after = catalog(db, args.max_entries).await?;
	ensure!(
		before.data == after.data
			&& before
				.roots
				.iter()
				.map(|r| &r.path)
				.collect::<BTreeSet<_>>()
				== after.roots.iter().map(|r| &r.path).collect::<BTreeSet<_>>(),
		"PostgreSQL storage roots changed during scan"
	);
	let mut relations = before.relations;
	relations.extend(after.relations);
	let allocation = inventory::account(&inventory, &relations)?;
	let free_after = free_space(&roots, &guard)?;
	let end = db_clock(db).await?;
	fresh(&start, &until, &end, &guard)?;
	let mut result = calculate_with_context(
		&allocation,
		sql_before,
		sql_after,
		Reservations {
			limit: &limit,
			remaining_download: args.remaining_download_bytes,
			context_prepaid: Some(0),
		},
		free_before.min(free_after).min(inventory.free),
		&start,
		&until,
	)?;
	if let Some(root) = &args.sync_root {
		limit.check_floor(root)?;
	}
	result.audit["version"] = json!("galaxy-external-ledger-v1");
	result.audit["entries_visited"] = json!(inventory.visited);
	result.audit["elapsed_ms"] = json!(u64::try_from(began.elapsed().as_millis())?);
	result.audit["free_before"] = json!(free_before);
	result.audit["free_after"] = json!(free_after);
	result.audit["scan_free_min"] = json!(inventory.free);
	result.audit["measured_at"] = json!(start);
	result.audit["valid_until"] = json!(until);
	result.audit["declared_root_count"] = json!(roots.len());
	result.audit["declarations"] = json!({"overall_roots":args.overall_root.len(),"source_roots":args.source_root.len(),"latest_roots":args.latest_root.len(),"history_roots":args.history_root.len(),"staging_roots":args.staging_root.len(),"backup_roots":args.backup_root.len(),"explicit_no_latest":args.no_latest,"explicit_no_history":args.no_history,"explicit_no_staging":args.no_staging,"explicit_no_backups":args.no_backups});
	Ok((result, guard))
}
struct Capped {
	bytes: Vec<u8>,
	max: usize,
}
impl Write for Capped {
	fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
		if bytes.len() > self.max.saturating_sub(self.bytes.len()) {
			return Err(std::io::Error::other("ledger output bound"));
		}
		self.bytes.extend_from_slice(bytes);
		Ok(bytes.len())
	}
	fn flush(&mut self) -> std::io::Result<()> {
		Ok(())
	}
}
fn encode(v: &impl Serialize, max: usize) -> Result<Vec<u8>> {
	let mut w = Capped {
		bytes: Vec::new(),
		max,
	};
	serde_json::to_writer(&mut w, v)?;
	Ok(w.bytes)
}
use std::os::unix::fs::MetadataExt;
pub struct Publisher {
	lock: File,
	parent: PathBuf,
	parent_id: (u64, u64),
	lock_path: PathBuf,
	output: PathBuf,
	pending: PathBuf,
}
impl Publisher {
	pub fn acquire(output: &Path, roots: &[Root]) -> Result<Self> {
		let publisher = Self::acquire_filesystem(output, roots)?;
		publisher.check_legacy_epoch()?;
		Ok(publisher)
	}
	fn acquire_filesystem(output: &Path, roots: &[Root]) -> Result<Self> {
		ensure!(output.is_absolute(), "publication output must be absolute");
		let parent = fs::canonicalize(output.parent().context("output parent required")?)?;
		ensure!(
			roots.iter().any(|r| parent.starts_with(&r.path)),
			"publication directory must be covered by declared overall/source/market roots"
		);
		ensure!(
			fs::metadata(&parent)?.mode() & 0o022 == 0,
			"publication directory must not be group/world writable"
		);
		let name = output
			.file_name()
			.and_then(|s| s.to_str())
			.context("UTF8 output filename required")?;
		ensure!(name.len() <= 128, "output filename bound");
		let output = parent.join(name);
		let lock_path = parent.join(format!(".{name}.producer.lock"));
		if let Ok(m) = fs::symlink_metadata(&lock_path) {
			ensure!(
				m.is_file()
					&& !m.file_type().is_symlink()
					&& m.nlink() == 1
					&& m.mode() & 0o022 == 0,
				"unsafe producer lock path"
			);
		}
		let lock = OpenOptions::new()
			.read(true)
			.write(true)
			.create(true)
			.truncate(false)
			.mode(0o600)
			.open(&lock_path)?;
		let m = lock.metadata()?;
		let path_m = fs::symlink_metadata(&lock_path)?;
		ensure!(
			m.is_file()
				&& path_m.is_file()
				&& m.nlink() == 1
				&& (m.dev(), m.ino()) == (path_m.dev(), path_m.ino())
				&& m.mode() & 0o022 == 0,
			"producer lock identity changed"
		);
		fs2::FileExt::try_lock_exclusive(&lock)
			.context("another producer holds publication lock")?;
		let parent_meta = fs::metadata(&parent)?;
		let pending = parent.join(format!(".{name}.{}.pending", std::process::id()));
		Ok(Self {
			lock,
			parent_id: (parent_meta.dev(), parent_meta.ino()),
			lock_path,
			parent,
			output,
			pending,
		})
	}
	fn check_identity(&self) -> Result<()> {
		let parent = fs::symlink_metadata(&self.parent)?;
		let lock = fs::symlink_metadata(&self.lock_path)?;
		let held = self.lock.metadata()?;
		ensure!(
			parent.is_dir()
				&& parent.mode() & 0o022 == 0
				&& (parent.dev(), parent.ino()) == self.parent_id,
			"publication parent identity/permissions changed"
		);
		ensure!(
			lock.is_file()
				&& lock.nlink() == 1
				&& lock.mode() & 0o022 == 0
				&& (lock.dev(), lock.ino()) == (held.dev(), held.ino()),
			"producer lock pathname identity changed"
		);
		Ok(())
	}
	fn context_epoch_path(&self) -> Result<PathBuf> {
		let name = self
			.output
			.file_name()
			.and_then(|name| name.to_str())
			.context("ledger filename required")?;
		Ok(self.parent.join(format!(".{name}.context-epoch.json")))
	}
	/// Presence is a durable stop condition, not a receipt to trust or delete.
	/// An ordinary zero-context producer cannot refresh an activated epoch.
	fn check_legacy_epoch(&self) -> Result<()> {
		self.check_identity()?;
		match fs::symlink_metadata(self.context_epoch_path()?) {
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
			Err(error) => Err(error).context("context epoch state unavailable"),
			Ok(_) => anyhow::bail!("context epoch requires an ownership-aware publisher"),
		}
	}
	fn stage_legacy(&self, bytes: &[u8]) -> Result<Pending> {
		self.check_legacy_epoch()?;
		ensure!(bytes.len() <= MAX_OUTPUT, "ledger publication bound");
		if let Ok(m) = fs::symlink_metadata(&self.output) {
			ensure!(
				m.is_file() && !m.file_type().is_symlink() && m.nlink() == 1,
				"unsafe existing ledger destination"
			);
		}
		let mut pending = Pending::create(&self.pending)?;
		pending.file.write_all(bytes)?;
		pending.file.sync_all()?;
		Ok(pending)
	}
	fn commit_legacy(&self, _pending: &Pending) -> Result<()> {
		self.check_legacy_epoch()?;
		fs::rename(&self.pending, &self.output)?;
		File::open(&self.parent)?.sync_all()?;
		Ok(())
	}

	pub async fn publish(
		&self,
		db: &mut PgConnection,
		result: &Computed,
		guard: &Guard,
		max: usize,
	) -> Result<()> {
		self.check_legacy_epoch()?;
		let start = DateTime::parse_from_rfc3339(&result.charges.measured_at)?;
		let until = DateTime::parse_from_rfc3339(&result.charges.valid_until)?;
		ensure!(
			until > start && until - start <= TimeDelta::seconds(60),
			"invalid publication freshness window"
		);
		let bytes = encode(&result.charges, max.min(MAX_OUTPUT))?;
		guard.check()?;
		let temp = self.stage_legacy(&bytes)?;
		fresh(
			&result.charges.measured_at,
			&result.charges.valid_until,
			&db_clock(db).await?,
			guard,
		)?;
		self.commit_legacy(&temp)?;
		// A stalled fsync/rename cannot renew freshness. Consumers must check the
		// exact validity window even if this post-publication check fails.
		fresh(
			&result.charges.measured_at,
			&result.charges.valid_until,
			&db_clock(db).await?,
			guard,
		)?;
		Ok(())
	}
}
struct Pending {
	file: File,
	path: PathBuf,
}
impl Pending {
	fn create(path: &Path) -> Result<Self> {
		Ok(Self {
			file: OpenOptions::new()
				.write(true)
				.create_new(true)
				.mode(0o600)
				.open(path)?,
			path: path.into(),
		})
	}
}
impl Drop for Pending {
	fn drop(&mut self) {
		if let (Ok(a), Ok(b)) = (self.file.metadata(), fs::symlink_metadata(&self.path))
			&& (a.dev(), a.ino()) == (b.dev(), b.ino())
			&& !b.file_type().is_symlink()
		{
			let _ = fs::remove_file(&self.path);
		}
	}
}
async fn cancelled(cancel: &Cancel) {
	while cancel.check().is_ok() {
		tokio::time::sleep(Duration::from_millis(25)).await;
	}
}
pub async fn run(args: Args, cancel: Cancel) -> Result<()> {
	args.validate()?;
	let roots = args.roots()?;
	let publisher = Publisher::acquire(&args.output, &roots)?;
	let mut db = tokio::time::timeout(
		Duration::from_secs(3),
		PgConnection::connect_with(&edda_pg_session::connect_options(Some(&args.database_url))?),
	)
	.await
	.context("ledger database connection deadline")??;
	let result = refresh(&mut db, &args, &publisher, &cancel).await;

	db.close().await?;
	result
}
async fn refresh(
	db: &mut PgConnection,
	args: &Args,
	publisher: &Publisher,
	cancel: &Cancel,
) -> Result<()> {
	args.validate()?;
	// Read-only session, including metadata queries. No schema/install/grant path.
	sqlx::raw_sql(
		"SET default_transaction_read_only=on; SET statement_timeout='3000ms'; SET lock_timeout='500ms'",
	)
	.execute(&mut *db)
	.await?;
	let mut allowance = args.report_bound;
	for pass in 0..args.runs {
		if cancel.check().is_err() {
			break;
		}
		let sample = tokio::select! {
			r=measure(db,args,cancel.clone())=>r,
			()=cancelled(cancel)=>break,
		};
		let (result, guard) = match sample {
			Ok(sample) => sample,
			Err(_) if cancel.check().is_err() => break,
			Err(error) => return Err(error),
		};
		let audit = encode(&result.audit, allowance.saturating_sub(1))?;
		if let Err(error) = publisher
			.publish(db, &result, &guard, args.report_bound)
			.await
		{
			if cancel.check().is_err() {
				break;
			}
			return Err(error);
		}
		allowance = allowance
			.checked_sub(audit.len() + 1)
			.context("cumulative output bound")?;
		std::io::stdout().write_all(&audit)?;
		std::io::stdout().write_all(b"\n")?;
		if pass + 1 < args.runs {
			tokio::select! {()=tokio::time::sleep(Duration::from_secs(args.interval_seconds))=>{},()=cancelled(cancel)=>break}
		}
	}
	Ok(())
}

#[cfg(test)]
#[path = "ledger/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "ledger/context_contract.rs"]
mod context_contract;
