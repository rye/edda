//! Report what a local Spansh dump would change, without importing it.
use crate::{
	ImportInterrupted, InterruptibleInput, Progress, check_import_interrupt,
	chunks::{Batch, Chunks},
	decode, import_signals, parser,
	scope::{Decision, Scope},
};
use anyhow::{Context, Result};
use edda_galaxy::{SpanshChanges, preview_spansh_changes};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
	cell::Cell,
	fs::File,
	io::BufReader,
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::{Duration, Instant},
};
use tokio::sync::{Mutex, mpsc};

const REPORT_INTERVAL: Duration = Duration::from_secs(30);

#[derive(clap::Args)]
pub struct Options {
	/// Local Spansh dump. Compare it before it is imported.
	#[arg(long)]
	input: PathBuf,
	#[arg(long, default_value = "gzip", value_parser = ["gzip", "zstd", "raw"])]
	encoding: String,
	/// Compare one of every N systems.
	#[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u64).range(1..))]
	every: u64,
	/// Stop after this many compared systems.
	#[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
	limit: Option<u64>,
	/// Systems compared at the same time, each on its own read-only connection.
	#[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(1..=8))]
	workers: u32,
	#[arg(long, default_value_t = 16_777_216)]
	max_record_bytes: usize,
}

/// How far the dump was read.
#[derive(Clone, Copy, Default)]
struct Scan {
	read: u64,
	/// Records without an address, a name or coordinates are never imported.
	deferred: u64,
	complete: bool,
}

#[derive(Default)]
struct State {
	changes: SpanshChanges,
	reported_at: Option<Instant>,
}

fn pool(url: Option<&str>, workers: u32) -> Result<PgPool> {
	let options = edda_pg_session::connect_options(Some(
		url.context("--database-url or DATABASE_URL required")?,
	))?;
	Ok(sqlx::postgres::PgPoolOptions::new()
		.max_connections(workers)
		.after_connect(|db, _| {
			Box::pin(async move {
				for setting in [
					"SET default_transaction_read_only = on",
					"SET statement_timeout = '120s'",
				] {
					sqlx::query(setting).execute(&mut *db).await?;
				}
				Ok(())
			})
		})
		.connect_lazy_with(options))
}

fn scan(options: &Options, stop: &AtomicBool, send: &mpsc::Sender<Arc<[Value]>>) -> Result<Scan> {
	let file =
		File::open(&options.input).with_context(|| format!("open {}", options.input.display()))?;
	let input = decode(BufReader::new(file), &options.encoding)?;
	let mut reader = BufReader::new(InterruptibleInput { input, stop });
	let scope = Scope::All { all: true };
	let mut result = Scan::default();
	let mut selected = 0;
	// Ends the scan at `--limit`, where the rest of the dump is not read.
	let limited = Cell::new(false);
	let mut chunks = Chunks::new(Progress::default());
	let mut emit = |batch: Batch| {
		if batch.values.is_empty() {
			return Ok(());
		}
		send.blocking_send(batch.values)
			.context("comparison stopped")
	};
	let scanned = parser::array(
		&mut reader,
		options.max_record_bytes,
		0,
		|ordinal, system| {
			check_import_interrupt(stop)?;
			if options.limit.is_some_and(|limit| selected == limit) {
				limited.set(true);
				anyhow::bail!("comparison limit reached");
			}
			result.read = ordinal;
			let mut decision = scope.spansh_decision(&system);
			result.deferred += u64::from(decision == Decision::Deferred);
			if !ordinal.is_multiple_of(options.every) {
				decision = Decision::Outside;
			}
			selected += u64::from(decision == Decision::Selected);
			chunks.accept(ordinal, decision, system, String::new(), 0, &mut emit)
		},
	);
	match scanned {
		Ok(_) => result.complete = true,
		Err(_) if limited.get() => {}
		Err(error) => return Err(error),
	}
	chunks.flush(&mut emit)?;
	Ok(result)
}

async fn compare(
	pool: PgPool,
	batches: Arc<Mutex<mpsc::Receiver<Arc<[Value]>>>>,
	state: Arc<Mutex<State>>,
) -> Result<()> {
	loop {
		let batch = batches.lock().await.recv().await;
		let Some(batch) = batch else { return Ok(()) };
		let changes = match preview(&pool, &batch).await {
			Ok(changes) => changes,
			// One retry covers a dropped connection or a canceled statement.
			Err(error) => {
				eprintln!("warning: retrying a batch: {error:#}");
				preview(&pool, &batch).await?
			}
		};
		let mut state = state.lock().await;
		state.changes += changes;
		let now = Instant::now();
		if state
			.reported_at
			.is_none_or(|at| now.duration_since(at) >= REPORT_INTERVAL)
		{
			state.reported_at = Some(now);
			eprintln!("compared {} systems", state.changes.systems.compared);
		}
	}
}

async fn preview(pool: &PgPool, systems: &[Value]) -> Result<SpanshChanges> {
	preview_spansh_changes(&mut *pool.acquire().await?, systems).await
}

/// Set `stop` when dropped, so the scan thread ends on every exit.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
	fn drop(&mut self) {
		self.0.store(true, Ordering::Relaxed);
	}
}

pub async fn run(url: Option<&str>, options: Options) -> Result<()> {
	let shutdown = import_signals()?;
	let pool = pool(url, options.workers)?;
	let (send, receive) = mpsc::channel(options.workers as usize);
	let stop = Arc::new(AtomicBool::new(false));
	let _stop = StopOnDrop(Arc::clone(&stop));
	let state = Arc::new(Mutex::new(State::default()));
	let batches = Arc::new(Mutex::new(receive));
	let started = Instant::now();
	let (input, every, workers) = (options.input.clone(), options.every, options.workers);
	let work = async {
		let mut jobs = tokio::task::JoinSet::new();
		for _ in 0..workers {
			jobs.spawn(compare(
				pool.clone(),
				Arc::clone(&batches),
				Arc::clone(&state),
			));
		}
		// Only the workers may keep the queue open: its scan stops with them.
		drop(batches);
		let scan = tokio::task::spawn_blocking(move || scan(&options, &stop, &send));
		while let Some(job) = jobs.join_next().await {
			// Dropping the set cancels the other workers.
			job??;
		}
		scan.await?
	};
	let result = tokio::select! {
		result = work => result,
		signal = shutdown => signal.map_err(Into::into).and(Err(ImportInterrupted.into())),
	};
	let scan = result.as_ref().copied().unwrap_or_default();
	let changes = state.lock().await.changes.clone();
	println!(
		"{}",
		report(&input, every, scan, &changes, started.elapsed())?
	);
	result.map(|_| ())
}

fn report(
	input: &Path,
	every: u64,
	scan: Scan,
	changes: &SpanshChanges,
	elapsed: Duration,
) -> Result<String> {
	Ok(serde_json::to_string_pretty(&json!({
		"input":input,
		"every":every,
		// False after an interruption, an error or `--limit`.
		"complete":scan.complete,
		"read":scan.read,
		"deferred":scan.deferred,
		"seconds":elapsed.as_secs(),
		"changes":changes,
	}))?)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn batches(every: u64, limit: Option<u64>) -> Result<(Scan, Vec<u64>)> {
		let mut file = tempfile::NamedTempFile::new()?;
		let systems: Vec<_> = (1..=100_u64)
			.map(|n| {
				let mut system =
					json!({"id64":n,"name":format!("S{n}"),"coords":{"x":1,"y":2,"z":3}});
				if n == 4 {
					system["coords"] = Value::Null;
				}
				system
			})
			.collect();
		serde_json::to_writer(&mut file, &systems)?;
		let options = Options {
			input: file.path().into(),
			encoding: "raw".into(),
			every,
			limit,
			workers: 1,
			max_record_bytes: 1024,
		};
		let (send, mut receive) = mpsc::channel(100);
		let scan = scan(&options, &AtomicBool::new(false), &send)?;
		drop(send);
		let mut ids = Vec::new();
		while let Ok(batch) = receive.try_recv() {
			ids.extend(batch.iter().filter_map(|system| system["id64"].as_u64()));
		}
		Ok((scan, ids))
	}

	#[test]
	fn a_scan_samples_located_systems_and_stops_at_the_limit() -> Result<()> {
		let (scan, ids) = batches(1, None)?;
		assert_eq!((scan.read, scan.deferred, scan.complete), (100, 1, true));
		assert_eq!(ids.len(), 99);
		let (scan, ids) = batches(2, None)?;
		assert!(scan.complete);
		// System 4 has no position.
		assert_eq!(ids[..3], [2, 6, 8]);
		let (scan, ids) = batches(10, Some(3))?;
		assert!(!scan.complete);
		assert_eq!(ids, [10, 20, 30]);
		Ok(())
	}
}
