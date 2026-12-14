//! Operator inspection and single-system transitions for tiered V1.
use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand, ValueEnum};
use edda_galaxy::tiered;
use edda_galaxy_contract::{SystemAddress, SystemKey, World, region};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{
	fs::File,
	io::Read,
	path::{Path, PathBuf},
	process::ExitCode,
};

const FIXTURE_RECORDS: usize = 1000;
const FIXTURE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Parser)]
#[command(about = "Inspect or transition one retained tiered V1 system")]
struct Cli {
	#[arg(long, env = "DATABASE_URL", hide_env_values = true)]
	database_url: String,
	#[command(subcommand)]
	command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum WorldArg {
	Live,
	Legacy,
	Unknown,
}
impl From<WorldArg> for World {
	fn from(value: WorldArg) -> Self {
		match value {
			WorldArg::Live => Self::Live,
			WorldArg::Legacy => Self::Legacy,
			WorldArg::Unknown => Self::Unknown,
		}
	}
}

#[derive(Args)]
struct Target {
	#[arg(long, value_enum)]
	world: WorldArg,
	#[arg(long)]
	address: u64,
}
impl Target {
	fn key(self) -> SystemKey {
		SystemKey {
			world: self.world.into(),
			address: SystemAddress::new(self.address),
		}
	}
}

#[derive(Subcommand)]
enum Command {
	/// Report baseline directory presence, cell, region and residency.
	Status(Target),
	/// Print the system projection used by tiered API readers.
	Show(Target),
	/// Replace this system's domain rows with one packed envelope.
	Pack {
		#[command(flatten)]
		target: Target,
		#[arg(long)]
		dry_run: bool,
	},
	/// Replace this system's packed envelope with complete domain rows.
	Unpack {
		#[command(flatten)]
		target: Target,
		#[arg(long)]
		dry_run: bool,
	},
	/// Load a bounded development fixture without coverage or market receipts.
	LoadSpansh {
		#[arg(long, value_enum)]
		world: WorldArg,
		#[arg(long)]
		file: PathBuf,
	},
}

fn fixture_records(bytes: &[u8]) -> Result<Vec<Value>> {
	ensure!(bytes.len() <= FIXTURE_BYTES, "fixture exceeds 4 MiB");
	let text = std::str::from_utf8(bytes)?.trim();
	let records: Vec<Value> = if text.starts_with('[') {
		serde_json::from_str(text).context("invalid fixture JSON array")?
	} else {
		text.lines()
			.filter(|line| !line.trim().is_empty())
			.take(FIXTURE_RECORDS + 1)
			.map(|line| serde_json::from_str(line).context("invalid fixture JSON line"))
			.collect::<Result<_>>()?
	};
	ensure!(
		(1..=FIXTURE_RECORDS).contains(&records.len()),
		"fixture requires 1 to 1000 records"
	);
	ensure!(
		records.iter().all(Value::is_object),
		"fixture records must be JSON objects"
	);
	Ok(records)
}

async fn load_fixture(db: &mut PgConnection, world: World, path: &Path) -> Result<Value> {
	ensure!(
		path.symlink_metadata()?.is_file(),
		"fixture must be a regular file"
	);
	let file = File::open(path)?;
	ensure!(
		file.metadata()?.len() <= FIXTURE_BYTES as u64,
		"fixture exceeds 4 MiB"
	);
	let mut bytes = Vec::new();
	file.take((FIXTURE_BYTES + 1) as u64)
		.read_to_end(&mut bytes)?;
	let records = fixture_records(&bytes)?;

	// Prepare and validate the whole fixture before opening write transactions.
	let directories = records
		.iter()
		.map(|record| tiered::spansh_directory(record, world, None))
		.collect::<Result<Vec<_>>>()?;
	let details = records
		.iter()
		.zip(&directories)
		.map(|(record, (entry, _))| {
			(region(entry.position_ly) == Some(18))
				.then(|| tiered::spansh_record(record, world, None))
				.transpose()
		})
		.collect::<Result<Vec<_>>>()?;

	let mut retained = 0;
	for ((entry, evidence), input) in directories.iter().zip(&details) {
		if let Some(input) = input {
			retained += usize::from(tiered::ingest_details(db, input).await?.details_retained);
		} else {
			tiered::ingest_index(db, entry, evidence).await?;
		}
	}
	Ok(json!({
		"operation": "load-spansh",
		"directory_records": directories.len(),
		"detail_records": retained,
		"import_run_receipts_written": false,
		"coverage_receipts_written": false,
		"market_observations_written": false,
		"fixture_coverage": "unknown",
		"production_import_command": "galaxy-import-v1"
	}))
}

async fn run(cli: Cli) -> Result<Value> {
	let mut db =
		PgConnection::connect_with(&edda_pg_session::connect_options(Some(&cli.database_url))?)
			.await
			.map_err(|_| anyhow::anyhow!("could not connect to the requested database"))?;
	let database: String = sqlx::query_scalar("SELECT current_database()")
		.fetch_one(&mut db)
		.await?;
	ensure!(
		!matches!(database.as_str(), "postgres" | "template0" | "template1"),
		"refusing a PostgreSQL maintenance/template database"
	);
	tiered::audit_tiered(&mut db).await?;
	let version: i32 = sqlx::query_scalar("SELECT max(version) FROM edda_galaxy_v1.migration")
		.fetch_one(&mut db)
		.await?;
	ensure!(
		version == tiered::TIERED_SCHEMA_VERSION,
		"install the current tiered schema with galaxy-schema install"
	);
	let result = match cli.command {
		Command::Status(target) => {
			serde_json::to_value(tiered::system_residency(&mut db, target.key()).await?)?
		}
		Command::Show(target) => tiered::read(&mut db, target.key())
			.await?
			.as_ref()
			.map(tiered::system_projection)
			.transpose()?
			.unwrap_or(Value::Null),
		Command::Pack { target, dry_run } => serde_json::to_value(
			tiered::set_system_packed(&mut db, target.key(), true, dry_run).await?,
		)?,
		Command::Unpack { target, dry_run } => serde_json::to_value(
			tiered::set_system_packed(&mut db, target.key(), false, dry_run).await?,
		)?,
		Command::LoadSpansh { world, file } => load_fixture(&mut db, world.into(), &file).await?,
	};
	db.close().await?;
	Ok(result)
}

#[tokio::main]
async fn main() -> ExitCode {
	edda_pg_session::set_default_application_name("edda-galaxy-residency");
	match run(Cli::parse()).await {
		Ok(mut value) => {
			value.sort_all_objects();
			println!("{value}");
			ExitCode::SUCCESS
		}
		Err(error) => {
			println!("{}", json!({"error": format!("{error:#}")}));
			ExitCode::FAILURE
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_lossless_system_address() -> Result<()> {
		let cli = Cli::try_parse_from([
			"galaxy-residency",
			"--database-url",
			"fixture",
			"status",
			"--world",
			"live",
			"--address",
			"18446744073709551615",
		])?;
		let Command::Status(target) = cli.command else {
			panic!("expected status");
		};
		assert_eq!(target.key().address.get(), u64::MAX);
		Ok(())
	}

	#[test]
	fn fixture_format_and_caps() -> Result<()> {
		assert_eq!(
			fixture_records(b"[{\"id64\":1}, {\"id64\":2}]")?,
			fixture_records(b"{\"id64\":1}\n\n{\"id64\":2}\n")?
		);
		assert!(fixture_records(b"[]").is_err());
		assert!(fixture_records(b"[true]").is_err());
		assert!(fixture_records(b"{} {}").is_err());
		assert!(fixture_records(&vec![b' '; FIXTURE_BYTES + 1]).is_err());
		assert!(fixture_records("{}\n".repeat(FIXTURE_RECORDS + 1).as_bytes()).is_err());
		assert!(
			fixture_records(format!("[{}{{}}]", "{},".repeat(FIXTURE_RECORDS)).as_bytes()).is_err()
		);
		Ok(())
	}
}
