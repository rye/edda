use crate::{
	ImportInterrupted, ResourceGuard, db, finish_import, import_signals, storage_limit::check_space,
};
use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use edda_galaxy::backfill::{
	Batch, BodySignals, BodyValues, DEFAULT_BATCH_SIZE, DryCursor, Extractor, MAX_BATCH_SIZE,
	RecordsBusy, Stations, System, batch, prepare,
};
use serde_json::json;
use sqlx::PgConnection;
use std::{
	future::{Future, ready},
	sync::atomic::{AtomicBool, Ordering},
	time::{Duration, Instant},
};

#[derive(Args)]
pub(crate) struct Options {
	/// Extractor to run. Scan validates the codec and records progress.
	#[arg(long, value_enum)]
	extractor: Choice,
	/// Restrict this worker to one of the 16 TOAST value-ID ranges.
	#[arg(long, value_parser = clap::value_parser!(u8).range(0..16))]
	shard: Option<u8>,
	/// Maximum number of chunks processed by this invocation.
	#[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
	limit: Option<u64>,
	/// Read from the start without calling extractor writes or changing progress.
	#[arg(long)]
	dry_run: bool,
	/// Maximum chunk entries read and checkpointed per transaction.
	#[arg(long, default_value_t = DEFAULT_BATCH_SIZE, value_parser = clap::value_parser!(u8).range(1..=i64::from(MAX_BATCH_SIZE)))]
	batch_size: u8,
	/// Delay after each committed batch, in milliseconds.
	#[arg(long, default_value_t = 25, value_parser = clap::value_parser!(u64).range(0..=1000))]
	delay_ms: u64,
}

impl Options {
	/// Application name of this extractor's database session.
	pub(crate) fn component(&self) -> &'static str {
		match self.extractor {
			Choice::Scan => "edda-backfill-scan",
			Choice::Stations => "edda-backfill-stations",
			Choice::BodySignals => "edda-backfill-body-signals",
			Choice::BodyValues => "edda-backfill-body-values",
		}
	}
}

#[derive(Clone, Copy, ValueEnum)]
enum Choice {
	Scan,
	Stations,
	BodySignals,
	BodyValues,
}

struct Scan;
impl Extractor for Scan {
	const NAME: &'static str = "scan";
	const REVISION: i32 = 1;

	fn write(
		&self,
		_: &mut PgConnection,
		_: &[System<'_>],
	) -> impl Future<Output = Result<()>> + Send {
		ready(Ok(()))
	}
}

/// Consecutive retries of one batch after a transient database error.
const MAX_RETRIES: u32 = 5;

/// Lock and statement timeouts, deadlocks and serialization failures roll back
/// the whole batch, so it can be retried from its committed cursor.
fn transient(error: &anyhow::Error) -> bool {
	error.chain().any(|cause| {
		cause
			.downcast_ref::<sqlx::Error>()
			.and_then(sqlx::Error::as_database_error)
			.and_then(sqlx::error::DatabaseError::code)
			.is_some_and(|code| matches!(code.as_ref(), "55P03" | "57014" | "40P01" | "40001"))
	})
}

#[derive(Debug, PartialEq, Eq)]
enum Failure {
	Stop,
	Busy,
	Retry,
	Fatal,
}

/// A record write lock wait that timed out is retried without a cap, so a worker
/// keeps queueing between import writes until the import finishes.
fn failure(error: &anyhow::Error, retries: u32, stopping: bool) -> Failure {
	let busy = error.downcast_ref::<RecordsBusy>().is_some();
	if !busy && !transient(error) {
		Failure::Fatal
	} else if stopping {
		Failure::Stop
	} else if busy {
		Failure::Busy
	} else if retries < MAX_RETRIES {
		Failure::Retry
	} else {
		Failure::Fatal
	}
}

#[derive(Default)]
struct Totals {
	chunks: u64,
	systems: u64,
	missing_mass: u64,
	bytes: u64,
	decoded_bytes: u64,
	retries: u64,
	read: Duration,
	decode: Duration,
	write: Duration,
}

impl Totals {
	fn add(&mut self, batch: &Batch) -> Result<()> {
		self.chunks += u64::from(batch.chunks);
		self.systems += u64::from(batch.systems);
		self.missing_mass += batch.missing_mass;
		self.bytes += u64::try_from(batch.compressed_bytes)?;
		self.decoded_bytes += u64::try_from(batch.decoded_bytes)?;
		self.read += batch.read;
		self.decode += batch.decode;
		self.write += batch.write;
		Ok(())
	}

	fn report<E: Extractor>(&self, elapsed: Duration, dry_run: bool, interrupted: bool) {
		#[expect(
			clippy::cast_precision_loss,
			reason = "throughput is approximate telemetry"
		)]
		let rate = |count: u64, duration: Duration| {
			(!duration.is_zero()).then(|| count as f64 / duration.as_secs_f64())
		};
		println!(
			"{}",
			json!({
				"extractor":E::NAME, "dry_run":dry_run, "interrupted":interrupted,
				"missing_mass":self.missing_mass,
				"chunks":self.chunks, "systems":self.systems, "compressed_bytes":self.bytes,
				"decoded_bytes":self.decoded_bytes, "retries":self.retries,
				"elapsed_seconds":elapsed.as_secs_f64(),
				"read_seconds":self.read.as_secs_f64(), "read_chunks_per_second":rate(self.chunks, self.read),
				"chunks_per_second":rate(self.chunks, elapsed), "systems_per_second":rate(self.systems, elapsed),
				"decode_seconds":self.decode.as_secs_f64(), "decode_systems_per_second":rate(self.systems, self.decode),
				"write_seconds":self.write.as_secs_f64(), "write_chunks_per_second":rate(self.chunks, self.write)
			})
		);
	}
}

pub(crate) async fn run(options: &Options, url: Option<&str>, guard: &ResourceGuard) -> Result<()> {
	match options.extractor {
		Choice::Scan => run_extractor(&Scan, options, url, guard).await,
		Choice::Stations => run_extractor(&Stations, options, url, guard).await,
		Choice::BodySignals => run_extractor(&BodySignals, options, url, guard).await,
		Choice::BodyValues => run_extractor(&BodyValues::configured()?, options, url, guard).await,
	}
}

async fn run_extractor<E: Extractor>(
	extractor: &E,
	options: &Options,
	url: Option<&str>,
	guard: &ResourceGuard,
) -> Result<()> {
	let volume = guard
		.database_volume
		.as_deref()
		.context("backfill requires --database-volume")?;
	let shutdown = import_signals()?;
	let stop = AtomicBool::new(false);
	let limit = options.limit.unwrap_or(u64::MAX);
	let mut totals = Totals::default();
	let started = Instant::now();
	// No checkpoint exists for setup, so shutdown can drop the connection
	// immediately without waiting for its temporary work table to finish.
	tokio::pin!(shutdown);
	check_space(volume, guard.reserve)?;
	let connection = tokio::select! {
		biased;
		signal = &mut shutdown => {
			signal?;
			None
		}
		db = setup::<E>(url, options) => Some(db?),
	};
	let setup_interrupted = connection.is_none();
	let work = async {
		let Some(mut db) = connection else {
			return Ok(());
		};
		let shards = options.shard.map_or(0..16, |shard| shard..shard + 1);
		for shard in shards {
			let mut dry = DryCursor::default();
			while !stop.load(Ordering::Relaxed) && totals.chunks < limit {
				check_space(volume, guard.reserve)?;
				let size =
					u8::try_from((limit - totals.chunks).min(u64::from(options.batch_size)))?;
				let mut retries = 0;
				let outcome = loop {
					let error = match batch(
						&mut db,
						extractor,
						shard,
						size,
						options.dry_run.then_some(&mut dry),
					)
					.await
					{
						Ok(outcome) => break outcome,
						Err(error) => error,
					};
					match failure(&error, retries, stop.load(Ordering::Relaxed)) {
						// A transient failure leaves the previous checkpoint intact.
						Failure::Stop => return Ok(()),
						Failure::Busy => {
							totals.retries += 1;
							eprintln!("Waiting for system record writes: {error:#}");
						}
						Failure::Retry => {
							retries += 1;
							totals.retries += 1;
							eprintln!("Retrying backfill batch {retries}/{MAX_RETRIES}: {error:#}");
							tokio::time::sleep(Duration::from_millis(250 << retries)).await;
						}
						Failure::Fatal => return Err(error),
					}
				};
				let Some(result) = outcome else {
					break;
				};
				totals.add(&result)?;
				if totals.chunks < limit && options.delay_ms != 0 && !stop.load(Ordering::Relaxed) {
					tokio::time::sleep(Duration::from_millis(options.delay_ms)).await;
				}
			}
			if stop.load(Ordering::Relaxed) || totals.chunks == limit {
				break;
			}
		}
		Ok(())
	};
	let interrupted = if setup_interrupted {
		drop(work);
		true
	} else {
		finish_import(Box::pin(work), &stop, shutdown).await?.0
	};
	totals.report::<E>(started.elapsed(), options.dry_run, interrupted);
	if interrupted {
		return Err(ImportInterrupted.into());
	}
	Ok(())
}

async fn setup<E: Extractor>(url: Option<&str>, options: &Options) -> Result<PgConnection> {
	let mut db = db(url).await?;
	let indexed: bool = sqlx::query_scalar(
		"SELECT EXISTS(SELECT 1 FROM pg_index WHERE indexrelid=to_regclass('edda_galaxy.galaxy_system_record_location_chunk') AND indisvalid)",
	)
	.fetch_one(&mut db)
	.await?;
	ensure!(
		indexed,
		"backfill requires a valid system record location chunk index (migration 0046)"
	);
	prepare::<E>(&mut db, options.shard, options.dry_run).await?;
	Ok(db)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn records_busy_retries_without_cap_until_stop() {
		let busy =
			|| anyhow::anyhow!("canceling statement due to lock timeout").context(RecordsBusy);
		assert_eq!(failure(&busy(), 0, false), Failure::Busy);
		assert_eq!(failure(&busy(), MAX_RETRIES, false), Failure::Busy);
		assert_eq!(failure(&busy(), MAX_RETRIES, true), Failure::Stop);
		let other = anyhow::anyhow!("decode failed");
		assert_eq!(failure(&other, 0, false), Failure::Fatal);
		assert_eq!(failure(&other, 0, true), Failure::Fatal);
	}
}
