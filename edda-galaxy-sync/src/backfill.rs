use crate::{
	ImportInterrupted, ResourceGuard, db, finish_import, import_signals, storage_limit::check_space,
};
use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use edda_galaxy::backfill::{
	Batch, BodySignals, BodyValues, DryCursor, Extractor, Stations, System, batch,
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
	/// Restrict this worker to one of the 16 hash ranges.
	#[arg(long, value_parser = clap::value_parser!(u8).range(0..16))]
	shard: Option<u8>,
	/// Maximum number of chunks processed by this invocation.
	#[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
	limit: Option<u64>,
	/// Read from the start without calling extractor writes or changing progress.
	#[arg(long)]
	dry_run: bool,
	/// Delay after each committed chunk, in milliseconds.
	#[arg(long, default_value_t = 25, value_parser = clap::value_parser!(u64).range(0..=1000))]
	delay_ms: u64,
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
/// the whole batch, so the same chunk can be retried from its committed cursor.
fn transient(error: &anyhow::Error) -> bool {
	error.chain().any(|cause| {
		cause
			.downcast_ref::<sqlx::Error>()
			.and_then(sqlx::Error::as_database_error)
			.and_then(sqlx::error::DatabaseError::code)
			.is_some_and(|code| matches!(code.as_ref(), "55P03" | "57014" | "40P01" | "40001"))
	})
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
		self.chunks += 1;
		self.systems += u64::from(batch.systems);
		self.missing_mass += batch.missing_mass;
		self.bytes += u64::try_from(batch.compressed_bytes)?;
		self.decoded_bytes += u64::try_from(batch.decoded_bytes)?;
		self.read += batch.read;
		self.decode += batch.decode;
		self.write += batch.write;
		Ok(())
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
	let work = async {
		let mut db = db(url).await?;
		let indexed: bool = sqlx::query_scalar(
			"SELECT EXISTS(SELECT 1 FROM pg_index WHERE indexrelid=to_regclass('edda_galaxy.galaxy_baseline_system_chunk') AND indisvalid)",
		)
		.fetch_one(&mut db)
		.await?;
		ensure!(
			indexed,
			"backfill requires a valid galaxy baseline chunk index (migration 0046)"
		);
		let shards = options.shard.map_or(0..16, |shard| shard..shard + 1);
		for shard in shards {
			let mut dry = DryCursor::default();
			while !stop.load(Ordering::Relaxed) && totals.chunks < limit {
				check_space(volume, guard.reserve)?;
				let mut retries = 0;
				let outcome = loop {
					match batch(
						&mut db,
						extractor,
						shard,
						options.dry_run.then_some(&mut dry),
					)
					.await
					{
						// A transient failure leaves the previous checkpoint intact.
						Err(error) if transient(&error) && stop.load(Ordering::Relaxed) => {
							return Ok(());
						}
						Err(error)
							if retries < MAX_RETRIES
								&& transient(&error)
								&& !stop.load(Ordering::Relaxed) =>
						{
							retries += 1;
							totals.retries += 1;
							eprintln!("Retrying backfill batch {retries}/{MAX_RETRIES}: {error:#}");
							tokio::time::sleep(Duration::from_millis(250 << retries)).await;
						}
						outcome => break outcome?,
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
	let (interrupted, ()) = finish_import(Box::pin(work), &stop, shutdown).await?;
	#[expect(
		clippy::cast_precision_loss,
		reason = "throughput is approximate telemetry"
	)]
	let rate = |count: u64, duration: Duration| {
		(!duration.is_zero()).then(|| count as f64 / duration.as_secs_f64())
	};
	let elapsed = started.elapsed();
	println!(
		"{}",
		json!({
			"extractor":E::NAME, "dry_run":options.dry_run, "interrupted":interrupted,
			"missing_mass":totals.missing_mass,
			"chunks":totals.chunks, "systems":totals.systems, "compressed_bytes":totals.bytes,
			"decoded_bytes":totals.decoded_bytes, "retries":totals.retries,
			"elapsed_seconds":elapsed.as_secs_f64(),
			"read_seconds":totals.read.as_secs_f64(), "read_chunks_per_second":rate(totals.chunks, totals.read),
			"chunks_per_second":rate(totals.chunks, elapsed), "systems_per_second":rate(totals.systems, elapsed),
			"decode_seconds":totals.decode.as_secs_f64(), "decode_systems_per_second":rate(totals.systems, totals.decode),
			"write_seconds":totals.write.as_secs_f64(), "write_chunks_per_second":rate(totals.chunks, totals.write)
		})
	);
	if interrupted {
		return Err(ImportInterrupted.into());
	}
	Ok(())
}
