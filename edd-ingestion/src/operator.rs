//! Commands for an operator, for the program `eddington`.
//!
//! They are there twice. Use `eddington import-work`, from `edd-importer`: it also checks the
//! login and that extracts are below the source root. `eddington catalog ingest`, from
//! `edd-catalog-cli`, does neither, and its `register` works only with a flag for development.
//!
//! [`Command`] is what clap parses, and [`execute`] runs it on a connection that the caller
//! has opened.
use crate::WorkOutcome;
use anyhow::{Result, ensure};
use clap::Subcommand;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{fs::File, io::Read, path::PathBuf, time::Duration};

/// Queue import jobs for the material catalog, and run them.
#[derive(Debug, Subcommand)]
pub enum Command {
	/// Create or update the database schemas of the catalog and of its import jobs.
	Migrate,
	/// Register a prepared extract, so that jobs can use it. Its files are checked, but not
	/// moved or copied.
	Register {
		/// Directory of the extract, which import or region-prepare wrote.
		#[arg(long)]
		extract_dir: PathBuf,
	},
	/// Ask for systems. This adds a job, or changes the job for the same systems and tier.
	Enqueue {
		/// JSON file with the request, up to 64 KiB.
		#[arg(long)]
		request_file: PathBuf,
	},
	/// Show how many jobs are in each state, and the jobs that changed last.
	Status {
		/// How many jobs to list, from 1 to 100.
		#[arg(long, default_value_t = 20)]
		limit: u32,
	},
	/// Tell the queue that you are going to remove the files of a source. Refused while a
	/// worker uses it. No files are deleted.
	SourceMissing {
		/// ID of the source, as register printed it.
		#[arg(long)]
		source_id: String,
	},
	/// Run jobs until a limit is reached. Ctrl-C stops: an unfinished job is rolled back, and
	/// is free again when its lease has run out.
	Work {
		/// Name of this worker in the database: letters, digits, "_", "." and "-".
		#[arg(long, default_value = "operator-worker")]
		worker_id: String,
		/// Stop after this many steps, from 1 to 10,000. A look at the queue without a job
		/// counts too. With 1, the command doesn't wait for a job.
		#[arg(long, default_value_t = 1)]
		max_jobs: u32,
		/// Stop after this many seconds, from 1 to 86,400.
		#[arg(long, default_value_t = 3600)]
		max_seconds: u32,
		/// Seconds to wait before looking again when no job is ready, from 1 to 30.
		#[arg(long, default_value_t = 5)]
		idle_seconds: u32,
		/// Seconds that a job may take before another worker can have it, from 1 to 300.
		#[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u32).range(1..=300))]
		lease_seconds: u32,
	},
}
/// Runs a command, and returns its report as JSON.
///
/// [`Command::Work`] also prints one line of JSON to the standard output after each step. It
/// returns when a limit is reached or on Ctrl-C.
///
/// # Errors
///
/// Returns an error if an argument is out of its range, or the operation fails. An attempt of
/// a job that fails is not an error of [`Command::Work`], but is in its output.
pub async fn execute(db: &mut PgConnection, command: Command) -> Result<Value> {
	match command {
		Command::Migrate => {
			crate::migrate(db).await?;
			Ok(json!({"migrations":edd_catalog::migration_versions(db).await?,"status":"applied"}))
		}
		Command::Register { extract_dir } => {
			let source = tokio::task::spawn_blocking(move || {
				edd_prepared_source::PreparedSource::inspect(&extract_dir)
			})
			.await??;
			let registration = crate::register_prepared_source(db, &source).await?;
			Ok(serde_json::to_value(registration)?)
		}
		Command::Enqueue { request_file } => {
			let mut raw = vec![];
			File::open(request_file)?
				.take(65537)
				.read_to_end(&mut raw)?;
			ensure!(raw.len() <= 65536, "the request file is larger than 64 KiB");
			let queued = crate::enqueue(db, &serde_json::from_slice(&raw)?).await?;
			Ok(serde_json::to_value(queued)?)
		}
		Command::Status { limit } => crate::status(db, limit).await,
		Command::SourceMissing { source_id } => {
			crate::mark_source_missing(db, &source_id).await?;
			Ok(json!({"source_id": source_id, "state": "missing", "bytes_deleted": false}))
		}
		Command::Work {
			worker_id,
			max_jobs,
			max_seconds,
			idle_seconds,
			lease_seconds,
		} => {
			ensure!(
				(1..=10000).contains(&max_jobs)
					&& (1..=86400).contains(&max_seconds)
					&& (1..=30).contains(&idle_seconds),
				"a limit is out of range: --max-jobs takes 1 to 10,000, --max-seconds 1 to 86,400, and --idle-seconds 1 to 30"
			);
			crate::code(&worker_id, 128)?;
			let started = tokio::time::Instant::now();
			let deadline = started + Duration::from_secs(u64::from(max_seconds));
			let mut completed = 0;
			let mut stopped = "job_budget";
			// One listener for the whole loop: a new one for each wait would miss an
			// interrupt that arrives between two waits.
			let interrupt = tokio::signal::ctrl_c();
			tokio::pin!(interrupt);
			for _ in 0..max_jobs {
				let outcome = tokio::select! {
					_ = &mut interrupt => {
						stopped = "shutdown";
						break;
					}
					() = tokio::time::sleep_until(deadline) => {
						stopped = "time_budget";
						break;
					}
					result = crate::run_one_with_lease(db, &worker_id, lease_seconds) => result?,
				};
				if matches!(outcome, WorkOutcome::Complete(_)) {
					completed += 1;
				}
				let idle = matches!(outcome, WorkOutcome::Idle | WorkOutcome::ResourcePaused(_));
				// Emit compact progress, never exception bodies, paths or secrets.
				println!("{}", serde_json::to_string(&outcome.report()?)?);
				if idle {
					if max_jobs == 1 {
						stopped = "idle";
						break;
					}
					tokio::select! {
						_ = &mut interrupt => {
							stopped = "shutdown";
							break;
						}
						() = tokio::time::sleep_until(deadline) => {
							stopped = "time_budget";
							break;
						}
						() = tokio::time::sleep(Duration::from_secs(u64::from(idle_seconds))) => {},
					}
				}
			}
			Ok(json!({
				"state":"stopped",
				"reason":stopped,
				"completed_jobs":completed,
				"elapsed_seconds":started.elapsed().as_secs(),
				"recovery":"cancelled active work rolls back and its finite lease is reclaimed on expiry"
			}))
		}
	}
}
