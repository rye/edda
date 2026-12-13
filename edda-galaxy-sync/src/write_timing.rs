use crate::reporting::{Retry, WRITE_DEADLINE, short_timeout};
use anyhow::Result;
use edda_galaxy::write_timing::{Observer, Phase};
use serde::Serialize;
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
use std::{
	path::Path,
	sync::{
		Arc, Mutex,
		atomic::{AtomicU64, Ordering},
	},
	time::{Duration, Instant},
};
use tokio::{sync::mpsc, task::JoinHandle};

const SECONDS: i64 = 60;
const BUCKETS: usize = 32;
const QUEUED_WINDOWS: usize = 12;

#[derive(Clone, Copy, Default, Serialize)]
#[expect(
	clippy::struct_field_names,
	reason = "the serialized key matches the write timing SQL column"
)]
struct Histogram {
	count: i64,
	rows: i64,
	total_micros: i64,
	max_micros: i64,
	errors: i64,
	// Bucket counts cover one minute. Keep the queued windows under 4.5 KiB each.
	histogram: [u32; BUCKETS],
}

impl Histogram {
	fn add(&mut self, elapsed: Duration, rows: u64, error: bool) {
		let micros = i64::try_from(elapsed.as_micros()).unwrap_or(i64::MAX);
		let bits = micros.cast_unsigned().bit_width();
		let bucket = usize::try_from(bits)
			.expect("bit width is at most 64")
			.min(BUCKETS - 1);
		self.histogram[bucket] = self.histogram[bucket].saturating_add(1);
		self.count = self.count.saturating_add(1);
		self.rows = self
			.rows
			.saturating_add(i64::try_from(rows).unwrap_or(i64::MAX));
		self.total_micros = self.total_micros.saturating_add(micros);
		self.max_micros = self.max_micros.max(micros);
		self.errors = self.errors.saturating_add(i64::from(error));
	}

	fn percentile(&self, percent: i64) -> i64 {
		let rank = (i128::from(self.count) * i128::from(percent) + 99) / 100;
		let mut cumulative = 0i128;
		for (index, count) in self.histogram.iter().enumerate() {
			cumulative += i128::from(*count);
			if cumulative >= rank {
				let upper = if index == BUCKETS - 1 {
					self.max_micros
				} else {
					(1 << index) - 1
				};
				return upper.min(self.max_micros);
			}
		}
		self.max_micros
	}
}

#[derive(Default)]
struct Window {
	start: i64,
	phases: [Histogram; Phase::ALL.len()],
}

struct Recorder {
	anchor: Instant,
	unix: i64,
	active: Window,
}

impl Recorder {
	fn new(anchor: Instant, unix: i64) -> Self {
		Self {
			anchor,
			unix,
			active: Window {
				start: unix.div_euclid(SECONDS) * SECONDS,
				..Window::default()
			},
		}
	}

	#[expect(
		clippy::cast_possible_wrap,
		reason = "elapsed seconds fit in i64 on supported monotonic clocks"
	)]
	fn advance(&mut self, now: Instant) -> Option<Window> {
		let unix = self.unix + now.duration_since(self.anchor).as_secs() as i64;
		let start = unix.div_euclid(SECONDS) * SECONDS;
		if self.active.start == start {
			return None;
		}
		let closed = std::mem::replace(
			&mut self.active,
			Window {
				start,
				..Window::default()
			},
		);
		closed.phases.iter().any(|p| p.count > 0).then_some(closed)
	}
}

struct Identity {
	process: String,
	root: String,
	source_kind: &'static str,
	fence: Option<crate::maintenance::Fence>,
}

pub struct Publisher(Option<JoinHandle<()>>);

impl Publisher {
	pub async fn finish(self) {
		if let Some(mut task) = self.0
			&& tokio::time::timeout(WRITE_DEADLINE, &mut task)
				.await
				.is_err()
		{
			task.abort();
			eprintln!("warning: galaxy write timing: shutdown deadline exceeded");
		}
	}
}

/// Keep parser and writer samples in the same per-import timing windows.
pub fn share(observer: Observer) -> (Observer, Observer) {
	let shared = Arc::new(Mutex::new(observer));
	let writer = Arc::clone(&shared);
	(
		Box::new(move |sample| writer.lock().unwrap()(sample)),
		Box::new(move |sample| shared.lock().unwrap()(sample)),
	)
}

#[expect(
	clippy::unchecked_time_subtraction,
	reason = "the subsecond wall-clock offset aligns the current monotonic instant to a second boundary"
)]
pub fn start(
	root: &Path,
	url: Option<&str>,
	source_kind: &'static str,
	fence: Option<crate::maintenance::Fence>,
) -> (Observer, Publisher) {
	let Some((root, options)) = root
		.canonicalize()
		.ok()
		.and_then(|path| path.into_os_string().into_string().ok())
		.filter(|path| path.len() <= 4096)
		.zip(url.and_then(|url| edda_pg_session::connect_options(Some(url)).ok()))
	else {
		eprintln!("warning: galaxy write timing: invalid connection options or canonical root");
		return (Box::new(|_| {}), Publisher(None));
	};
	let identity = Identity {
		process: format!("{}-{}", std::process::id(), uuid::Uuid::new_v4()),
		root,
		source_kind,
		fence,
	};
	let now = chrono::Utc::now();
	let anchor = Instant::now() - Duration::from_nanos(u64::from(now.timestamp_subsec_nanos()));
	let (send, recv) = mpsc::channel(QUEUED_WINDOWS);
	let dropped = Arc::new(AtomicU64::new(0));
	let task = tokio::spawn(publish(identity, options, recv, Arc::clone(&dropped)));
	let mut recorder = Recorder::new(anchor, now.timestamp());
	let observer = Box::new(move |sample| {
		if send.is_closed() {
			return;
		}
		if let Some(window) = recorder.advance(Instant::now())
			&& matches!(
				send.try_send(window),
				Err(mpsc::error::TrySendError::Full(_))
			) {
			dropped.fetch_add(1, Ordering::Relaxed);
		}
		if let Some((phase, elapsed, rows, error)) = sample {
			recorder.active.phases[phase as usize].add(elapsed, rows, error);
		}
	});
	(observer, Publisher(Some(task)))
}

async fn publish(
	identity: Identity,
	options: PgConnectOptions,
	mut recv: mpsc::Receiver<Window>,
	dropped: Arc<AtomicU64>,
) {
	let mut retry = Retry::default();
	let mut db = None;
	let mut warned = false;
	while let Some(window) = recv.recv().await {
		// Keep the same key and payload on an ambiguous commit. Retrying replaces
		// that window in full, so an uncertain outcome cannot double its counts.
		loop {
			match tokio::time::timeout(WRITE_DEADLINE, async {
				let connection = match &mut db {
					Some(connection) => connection,
					slot => slot.insert(PgConnection::connect_with(&options).await?),
				};
				flush(connection, &identity, &window).await
			})
			.await
			{
				Ok(Ok(())) => {
					retry = Retry::default();
					warned = false;
					break;
				}
				Ok(Err(error)) if missing_table(&error) => {
					eprintln!(
						"warning: galaxy write timing: table missing; run migrate before restarting"
					);
					return;
				}
				_ => {
					db = None;
					if !warned {
						eprintln!("warning: galaxy write timing: publication failed; will retry");
						warned = true;
					}
					if recv.is_closed() {
						return;
					}
					let next = retry.failed(Instant::now());
					tokio::time::sleep_until(next.into()).await;
				}
			}
		}
		let gap = dropped.swap(0, Ordering::Relaxed);
		if gap > 0 {
			eprintln!(
				"warning: galaxy write timing: dropped {gap} closed windows while publication was backlogged"
			);
		}
	}
}

fn missing_table(error: &anyhow::Error) -> bool {
	error
		.downcast_ref::<sqlx::Error>()
		.and_then(sqlx::Error::as_database_error)
		.and_then(sqlx::error::DatabaseError::code)
		.as_deref()
		== Some("42P01")
}

#[derive(Serialize)]
struct PhaseRow<'a> {
	phase: &'static str,
	#[serde(flatten)]
	stats: &'a Histogram,
	p50_micros: i64,
	p95_micros: i64,
}

async fn flush(db: &mut PgConnection, identity: &Identity, window: &Window) -> Result<()> {
	let rows: Vec<_> = Phase::ALL
		.into_iter()
		.zip(&window.phases)
		.filter(|(_, stats)| stats.count > 0)
		.map(|(phase, stats)| PhaseRow {
			phase: phase.name(),
			stats,
			p50_micros: stats.percentile(50),
			p95_micros: stats.percentile(95),
		})
		.collect();
	let mut tx = db.begin().await?;
	short_timeout(&mut tx).await?;
	if let Some(fence) = &identity.fence {
		fence.check(&mut tx).await?;
	}
	sqlx::query(include_str!("write_timing.sql"))
		.bind(window.start)
		.bind(&identity.process)
		.bind(&identity.root)
		.bind(identity.source_kind)
		.bind(sqlx::types::Json(rows))
		.execute(&mut *tx)
		.await?;
	sqlx::query(
		"DELETE FROM edda_galaxy.write_timing WHERE ctid IN (
			SELECT ctid FROM edda_galaxy.write_timing
			WHERE window_end < now() - interval '7 days'
			ORDER BY window_end LIMIT 500 FOR UPDATE SKIP LOCKED
		)",
	)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn write_timing_buckets_and_percentiles() {
		let mut histogram = Histogram::default();
		for micros in [0, 1, 2, 3, 4, 7, 8, 900] {
			histogram.add(Duration::from_micros(micros), 2, micros == 900);
		}
		assert_eq!(&histogram.histogram[..5], &[1, 1, 2, 2, 1]);
		assert_eq!(histogram.histogram[10], 1);
		assert_eq!(histogram.percentile(50), 3);
		assert_eq!(histogram.percentile(95), 900);
		assert_eq!(histogram.rows, 16);
		assert_eq!(histogram.errors, 1);
		histogram.add(Duration::from_secs(10_000), 0, false);
		assert_eq!(histogram.histogram[31], 1);
		assert_eq!(histogram.percentile(95), 10_000_000_000);
	}

	#[test]
	fn write_timing_rollover_and_bounds() {
		let now = Instant::now();
		let mut recorder = Recorder::new(now, 119);
		assert!(recorder.advance(now + Duration::from_millis(999)).is_none());
		let phase = Phase::Apply as usize;
		for _ in 0..100_000 {
			recorder.active.phases[phase].add(Duration::from_micros(3), 1, false);
		}
		let window = recorder.advance(now + Duration::from_secs(1)).unwrap();
		assert_eq!(window.start, 60);
		assert_eq!(window.phases[phase].count, 100_000);
		assert_eq!(recorder.active.start, 120);
		assert_eq!(recorder.active.phases[phase].count, 0);
		assert!(recorder.advance(now + Duration::from_secs(600)).is_none());
		assert_eq!(std::mem::size_of::<Histogram>(), 168);
		assert!(std::mem::size_of::<Window>() <= 4608);
		let (send, _recv) = mpsc::channel(QUEUED_WINDOWS);
		for _ in 0..QUEUED_WINDOWS {
			send.try_send(Window::default()).ok().unwrap();
		}
		assert!(matches!(
			send.try_send(window),
			Err(mpsc::error::TrySendError::Full(_))
		));
	}

	#[test]
	fn write_timing_backoff_is_capped() {
		let mut now = Instant::now();
		let mut retry = Retry::default();
		for seconds in [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 600, 600] {
			let due = retry.failed(now);
			assert_eq!(due, now + Duration::from_secs(seconds));
			assert!(!retry.ready(due.checked_sub(Duration::from_millis(1)).unwrap()));
			assert!(retry.ready(due));
			now = due;
		}
		assert!(Retry::default().ready(now));
	}

	#[tokio::test]
	#[ignore = "requires a disposable PostgreSQL test database"]
	async fn write_timing_postgres_migration_retention_and_missing_table() -> Result<()> {
		#[cfg(unix)]
		let pg =
			edda_test_support::IsolatedPostgres::start_loopback(Duration::from_secs(120)).await?;
		#[cfg(unix)]
		let database = pg.create_database().await?;
		#[cfg(not(unix))]
		let database = edda_test_support::TestDatabase::create().await?;
		let mut db = database.connect().await?;
		let identity = || Identity {
			process: "test-process".into(),
			root: "/synthetic".into(),
			source_kind: "eddn",
			fence: None,
		};
		let start = chrono::Utc::now().timestamp().div_euclid(60) * 60 - 60;
		let window = || {
			let mut window = Window {
				start,
				..Window::default()
			};
			window.phases[Phase::Apply as usize].add(Duration::from_micros(10), 1, false);
			window
		};
		assert!(missing_table(
			&flush(&mut db, &identity(), &window()).await.unwrap_err()
		));
		let (send, recv) = mpsc::channel(2);
		send.try_send(window()).ok().unwrap();
		tokio::time::timeout(
			WRITE_DEADLINE,
			publish(identity(), database.options(), recv, Arc::default()),
		)
		.await?;
		assert!(send.is_closed());

		edda_galaxy::migrate(&mut db).await?;
		edda_galaxy::migrate(&mut db).await?;
		let installed: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM edda_galaxy.migration WHERE version = 45)",
		)
		.fetch_one(&mut db)
		.await?;
		assert!(installed);
		let (send, recv) = mpsc::channel(2);
		send.try_send(window()).ok().unwrap();
		drop(send);
		publish(identity(), database.options(), recv, Arc::default()).await;
		let row: (i64, i64, i64, i64, i64, Vec<i64>) = sqlx::query_as(
			"SELECT count, rows, p50_micros, p95_micros, max_micros, histogram FROM edda_galaxy.write_timing"
		).fetch_one(&mut db).await?;
		assert_eq!((row.0, row.1, row.2, row.3, row.4), (1, 1, 10, 10, 10));
		assert_eq!(row.5.len(), 32);
		assert_eq!(row.5[4], 1);
		assert!(
			sqlx::query("UPDATE edda_galaxy.write_timing SET histogram=ARRAY[1]")
				.execute(&mut db)
				.await
				.is_err()
		);
		sqlx::query(
			"INSERT INTO edda_galaxy.write_timing
			SELECT window_start - interval '8 days', window_end - interval '8 days',
				i::text, root, source_kind, phase, count, rows, total_micros, max_micros,
				p50_micros, p95_micros, errors, histogram
			FROM edda_galaxy.write_timing CROSS JOIN generate_series(1, 501) i",
		)
		.execute(&mut db)
		.await?;
		flush(&mut db, &identity(), &window()).await?;
		let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.write_timing")
			.fetch_one(&mut db)
			.await?;
		assert_eq!(remaining, 2);
		flush(&mut db, &identity(), &window()).await?;
		let counts: Vec<i64> = sqlx::query_scalar("SELECT count FROM edda_galaxy.write_timing")
			.fetch_all(&mut db)
			.await?;
		assert_eq!(counts, [1]);
		sqlx::query("ALTER TABLE edda_galaxy.write_timing ADD COLUMN drift text")
			.execute(&mut db)
			.await?;
		assert!(
			edda_galaxy::migrate(&mut db)
				.await
				.unwrap_err()
				.to_string()
				.contains("schema drift: write timing")
		);
		Ok(())
	}
}
