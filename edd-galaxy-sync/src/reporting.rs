use crate::{
	coverage::{self, Detail, GridSpec, Tallies},
	database::{
		Address, Cause, Connection, Fence,
		imports::{self, ImportKey},
		sizes,
	},
	import::Progress,
};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::Value;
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
pub(crate) struct Config {
	pub database_volume_path: Option<PathBuf>,
	pub coverage_detail: Option<Detail>,
	pub fence: Option<Fence>,
	missing: Arc<AtomicBool>,
}
impl Config {
	pub(crate) fn new(
		database_volume_path: Option<PathBuf>,
		coverage_detail: Option<Detail>,
	) -> Self {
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

pub(crate) struct Import {
	key: ImportKey,
	config: Config,
	total: u64,
	address: Option<Address>,
	db: Option<Connection>,
	cadence: Cadence,
	retry: Retry,
	database_size: Option<(Instant, Option<i64>)>,
	tallies: Option<Tallies>,
	warned: bool,
}

impl Import {
	pub(crate) async fn open(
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
		let address = canonical_root.as_ref().and_then(|_| Address::new(url).ok());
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
			address,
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
		if import.address.is_none() {
			import
				.warn("the database address is not valid, or the path of the root cannot be used");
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
		let address = self
			.address
			.as_ref()
			.context("missing reporting connection options")?;
		self.db = Some(address.connect().await?);
		Ok(())
	}

	async fn resume(&mut self, ordinal: u64) -> Result<Option<Tallies>> {
		let db = self.db.as_mut().context("missing reporting connection")?;
		let saved = imports::resume(db, &self.key, i64::try_from(ordinal)?).await?;
		if let Some(saved) = saved {
			let mut tallies = Tallies::restore(
				&saved.data,
				saved.categories,
				saved.published_at.parse::<DateTime<Utc>>()?,
			)?;
			tallies.resumed_gap_ordinals += ordinal - u64::try_from(saved.ordinal)?;
			Ok(Some(tallies))
		} else {
			Ok(None)
		}
	}

	pub(crate) fn spansh(&mut self, values: &[Value]) {
		if let Some(tallies) = &mut self.tallies {
			for value in values {
				tallies.spansh(value);
			}
		}
	}
	pub(crate) fn archive(&mut self, record: &Value) {
		if let Some(tallies) = &mut self.tallies {
			tallies.archive(record);
		}
	}

	pub(crate) async fn publish(&mut self, p: &Progress, position: Option<u64>, stopping: bool) {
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
		if self.address.is_none() || !self.retry.ready(now) {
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
				eprintln!("The dashboard gets the progress of the import again");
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
		let address = self.address.as_ref()?;
		// A separate connection keeps a slow or canceled size probe out of the
		// progress transaction. The probe has only a fraction of its deadline.
		let bytes = tokio::time::timeout(SIZE_DEADLINE, async {
			sizes::database_soon(&mut address.connect().await?).await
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
		imports::save_progress(
			db,
			self.config.fence.as_ref(),
			&self.key,
			&imports::Sample {
				ordinal: i64::try_from(p.ordinal)?,
				selected: i64::try_from(p.selected)?,
				outside: i64::try_from(p.outside)?,
				deferred: i64::try_from(p.deferred)?,
				complete: p.complete,
				skipped_future_patches: i64::try_from(p.skipped_future_patches)?,
				source_position: position.and_then(|n| i64::try_from(n).ok()),
				source_total: i64::try_from(self.total).ok(),
				root_free,
				root_total,
				volume_free,
				volume_total,
				database_bytes: bytes,
			},
			stopping || p.complete,
		)
		.await
	}

	async fn snapshot(&mut self, p: &Progress) -> Result<()> {
		let Some(tallies) = &self.tallies else {
			return Ok(());
		};
		let (mut data, categories) = tallies.snapshot();
		coverage::fit_snapshot(&mut data)?;
		let db = self.db.as_mut().context("missing reporting connection")?;
		let ordinal = i64::try_from(p.ordinal)?;
		imports::save_coverage(
			db,
			self.config.fence.as_ref(),
			&self.key,
			(ordinal, p.complete),
			&data,
			categories,
		)
		.await
	}

	fn warn(&mut self, reason: &str) {
		if !self.warned {
			eprintln!("warning: the dashboard does not get the progress of the import: {reason}");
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
		match Cause::of(err) {
			Some(Cause::MissingTable) => {
				if !self.config.missing.swap(true, Ordering::Relaxed) {
					eprintln!(
						"warning: the dashboard does not get the progress of the import, because its tables are missing; run `eddington galaxy migrate` before the next import"
					);
				}
				self.db = None;
				self.tallies = None;
			}
			Some(Cause::Canceled) => self.timed_out(),
			cause => {
				if matches!(cause, Some(Cause::Unreachable | Cause::Protocol)) {
					self.db = None;
				}
				self.warn("it could not be written or read; trying again");
			}
		}
	}

	fn timed_out(&mut self) {
		self.warn("the database took too long; trying again");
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

#[cfg(test)]
mod tests;
