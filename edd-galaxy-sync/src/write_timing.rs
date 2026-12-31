use crate::{
	database::{Address, Cause, Connection, Fence, write_timing as stored},
	reporting::{Retry, WRITE_DEADLINE},
};
use anyhow::Result;
use edd_galaxy::write_timing::{Observer, Phase};
use serde::Serialize;
use std::{
	path::Path,
	sync::{
		Arc,
		atomic::{AtomicU64, Ordering},
	},
	time::{Duration, Instant},
};
use tokio::{sync::mpsc, task::JoinHandle};

const SECONDS: i64 = 60;
const BUCKETS: usize = 32;
const QUEUED_WINDOWS: usize = 12;

#[derive(Clone, Copy, Default, Serialize)]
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
	fence: Option<Fence>,
}

pub(crate) struct Publisher(Option<JoinHandle<()>>);

impl Publisher {
	pub(crate) async fn finish(self) {
		if let Some(mut task) = self.0
			&& tokio::time::timeout(WRITE_DEADLINE, &mut task)
				.await
				.is_err()
		{
			task.abort();
			eprintln!(
				"warning: the last write times may not be recorded, because that took too long"
			);
		}
	}
}

#[expect(
	clippy::unchecked_time_subtraction,
	reason = "the subsecond wall-clock offset aligns the current monotonic instant to a second boundary"
)]
pub(crate) fn start(
	root: &Path,
	url: Option<&str>,
	source_kind: &'static str,
	fence: Option<Fence>,
) -> (Observer, Publisher) {
	let Some((root, address)) = root
		.canonicalize()
		.ok()
		.and_then(|path| path.into_os_string().into_string().ok())
		.filter(|path| path.len() <= 4096)
		.zip(Address::new(url).ok())
	else {
		eprintln!(
			"warning: write times are not recorded, because the database address is not valid or the path of the root cannot be used"
		);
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
	let task = tokio::spawn(publish(identity, address, recv, Arc::clone(&dropped)));
	let mut recorder = Recorder::new(anchor, now.timestamp());
	let observer: Observer = Box::new(move |timing| {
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
		if let Some(timing) = timing {
			let phase = &mut recorder.active.phases[timing.phase as usize];
			phase.add(timing.elapsed, timing.rows, timing.has_failed);
		}
	});
	(observer, Publisher(Some(task)))
}

async fn publish(
	identity: Identity,
	address: Address,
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
					slot => slot.insert(address.connect().await?),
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
				Ok(Err(error)) if Cause::of(&error) == Some(Cause::MissingTable) => {
					eprintln!(
						"warning: write times are not recorded, because their table is missing; run `eddington galaxy migrate` and start this program again"
					);
					return;
				}
				_ => {
					db = None;
					if !warned {
						eprintln!("warning: write times could not be recorded; trying again");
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
				"warning: the write times of {gap} measured periods were lost, because they could not be recorded in time"
			);
		}
	}
}

#[derive(Serialize)]
struct PhaseRow<'a> {
	phase: &'static str,
	#[serde(flatten)]
	stats: &'a Histogram,
	p50_micros: i64,
	p95_micros: i64,
}

async fn flush(db: &mut Connection, identity: &Identity, window: &Window) -> Result<()> {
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
	stored::save(
		db,
		identity.fence.as_ref(),
		&stored::Window {
			start: window.start,
			process: &identity.process,
			root: &identity.root,
			source_kind: identity.source_kind,
			phases: rows,
		},
	)
	.await
}

#[cfg(test)]
mod tests;
