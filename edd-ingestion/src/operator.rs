//! Operator-only command composition shared by the importer and maintenance CLI.
use crate::WorkOutcome;
use anyhow::{Result, ensure};
use clap::Subcommand;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{fs::File, io::Read, path::PathBuf, time::Duration};

#[derive(Debug, Subcommand)]
pub enum Command {
	Migrate,
	/// Register verified prepared bytes, without downloading or moving source files.
	Register {
		#[arg(long)]
		extract_dir: PathBuf,
	},
	/// Read a bounded operator request document; no raw journal/private payloads.
	Enqueue {
		#[arg(long)]
		request_file: PathBuf,
	},
	Status {
		#[arg(long, default_value_t = 20)]
		limit: u32,
	},
	/// Mark a source missing before operator removal; active leases refuse this.
	SourceMissing {
		#[arg(long)]
		source_id: String,
	},
	/// Bounded worker process. Defaults to one unit; Ctrl-C cancels/rolls back work.
	Work {
		#[arg(long, default_value = "operator-worker")]
		worker_id: String,
		#[arg(long, default_value_t = 1)]
		max_jobs: u32,
		#[arg(long, default_value_t = 3600)]
		max_seconds: u32,
		#[arg(long, default_value_t = 5)]
		idle_seconds: u32,
		#[arg(long, default_value_t=120, value_parser=clap::value_parser!(u32).range(1..=300))]
		lease_seconds: u32,
	},
}
/// Runs an operator command, and returns its report.
///
/// # Errors
/// Returns an error if the selected ingestion operation rejects its arguments or fails.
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
			ensure!(raw.len() <= 65536, "work request exceeds 64 KiB");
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
				"worker requires finite job/time/idle budgets"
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
					_=&mut interrupt=>{stopped="shutdown";break;},
					()=tokio::time::sleep_until(deadline)=>{stopped="time_budget";break;},
					result=crate::run_one_with_lease(db,&worker_id,lease_seconds)=>result?,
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
						_=&mut interrupt=>{stopped="shutdown";break;},
						()=tokio::time::sleep_until(deadline)=>{stopped="time_budget";break;},
						()=tokio::time::sleep(Duration::from_secs(u64::from(idle_seconds)))=>{},
					}
				}
			}
			Ok(
				json!({"state":"stopped","reason":stopped,"completed_jobs":completed,"elapsed_seconds":started.elapsed().as_secs(),"recovery":"cancelled active work rolls back and its finite lease is reclaimed on expiry"}),
			)
		}
	}
}
