//! The command line `eddington catalog`, with which an operator looks after the material
//! catalog.
//!
//! The *material catalog* is the PostgreSQL schema `edda_catalog`, which the crate
//! `edd-catalog` explains. It is not the schema `galaxy` that the dashboard searches. The
//! documentation of the program `eddington` explains both, and has the commands for the
//! other one.
//!
//! [`run_cli`] is all that other crates can use. The program `eddington` calls it. To do
//! the same from Rust, call the crate behind a command:
//!
//! | Commands | Crate |
//! |---|---|
//! | `load`, `reconcile-extract`, `get-system`, `get-body`, `coverage`, `select-position`, `resume-position-policy`, `prune-retention-plans`, `configure-reader` | `edd-catalog` |
//! | `search` | `edd-search` |
//! | `migrate`, `runtime` | `edd-runtime` |
//! | `cache` | `edd-cache` |
//! | `ingest` | `edd-ingestion` |
//!
//! `migrate` creates the tables of the catalog and also those of the import jobs, of the
//! cache and of the role names. `runtime` sets up database roles, makes and restores
//! backups, and measures storage.
//!
//! Prefer `eddington import-work` to `ingest`. It has the same commands, and also checks
//! the directory of the extracts, the database login and the free space.
//!
//! A command prints its result as JSON to standard output. `eddington catalog COMMAND
//! --help` lists the options.
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use edd_domain::PositionLy;
use edd_domain::confirmed_location::{self, ConfirmedLocation, DecodeError};
use edd_reader_client::{ServerUrlError, TokenFileError};
use serde_json::Value;
use sqlx::{
	Connection,
	postgres::{PgConnectOptions, PgConnection},
};
use std::{
	fs::File,
	io::Read,
	path::{Path, PathBuf},
	time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_CONTEXT_BYTES: usize = 1024 * 1024;
const CONNECTION: edd_config::Bindings<'static> = edd_config::Bindings {
	root: &[edd_config::MANAGEMENT_DATABASE],
	subcommand: Some(edd_config::SubcommandBindings {
		name: "search",
		bindings: &[
			edd_config::READER_SERVER.with_flag("commander-server"),
			edd_config::READER_TOKEN,
			edd_config::READER_HTTP,
			edd_config::READER_COMMANDER,
		],
		opt_out_flag: "center-file",
	}),
};

#[derive(Parser)]
#[command(
	about = "Manage and search the material catalog, and manage the journal indexes and backups of commanders"
)]
struct Args {
	/// Target database; defaults to PGDATABASE, then edda-dev.
	#[arg(long)]
	database: Option<String>,
	/// Let "ingest register" run without measured resource limits. Only for development
	/// in a database of its own; otherwise use "eddington import-work register".
	#[arg(long, global = true)]
	allow_unmeasured_resources_for_development: bool,
	#[command(subcommand)]
	command: Command,
}
#[derive(Subcommand)]
enum Command {
	/// Create the tables of the material catalog, or bring them up to date.
	Migrate,
	/// Set up the database roles, make and restore backups, and measure storage.
	Runtime {
		#[command(subcommand)]
		command: edd_runtime::operator::Command,
	},
	/// Manage which systems get details and which can lose them.
	Cache {
		#[command(subcommand)]
		command: edd_cache::operator::Command,
	},
	/// Register prepared sources and manage import jobs.
	Ingest {
		#[command(subcommand)]
		command: edd_ingestion::operator::Command,
	},
	/// Create the restricted database role that can only read the public catalog.
	ConfigureReader,
	/// Import a prepared extract again, also the systems that the catalog still has. Use
	/// it when records had no game identity before and a later import has made it known.
	ReconcileExtract {
		/// Directory of the prepared extract, with manifest.json and systems.jsonl.
		#[arg(long)]
		extract_dir: PathBuf,
	},
	/// Show what the catalog knows about a system, with its bodies and the sources.
	GetSystem {
		/// The game's number of the system. Give this or --name.
		#[arg(long, conflicts_with = "name")]
		system_address: Option<String>,
		/// The whole name of the system, in any case. Several systems can have the same
		/// one.
		#[arg(long, conflicts_with = "system_address")]
		name: Option<String>,
		/// Most bodies, and most systems of the same name, to show (1 to 100).
		#[arg(long, default_value_t = 20)]
		limit: u32,
	},
	/// Show what the catalog knows about one body, with its materials and their source.
	GetBody {
		/// The game's number of the system.
		#[arg(long)]
		system_address: String,
		/// The game's number of the body within its system.
		#[arg(long)]
		game_body_id: u64,
	},
	/// Make a system take its position from a certain artifact, against the usual rule.
	/// Use it if the newest observation is wrong.
	SelectPosition {
		/// The game's number of the system.
		#[arg(long)]
		system_address: String,
		/// Key of the artifact, as "coverage" shows it. It must have a position for the
		/// system.
		#[arg(long)]
		artifact_key: String,
		/// Catalog generation that "get-system" showed. If the catalog has changed since,
		/// nothing happens.
		#[arg(long)]
		expected_generation: i64,
		/// Why, in up to 500 bytes. It is saved with the choice.
		#[arg(long)]
		reason: String,
	},
	/// End a choice of select-position, so that the newest observation counts again.
	ResumePositionPolicy {
		/// The game's number of the system.
		#[arg(long)]
		system_address: String,
		/// Catalog generation that "get-system" showed. If the catalog has changed since,
		/// nothing happens.
		#[arg(long)]
		expected_generation: i64,
	},
	/// List old plans to delete details, and remove them with --execute. Only plans that
	/// were carried out or have expired count.
	PruneRetentionPlans {
		/// Least age of a plan in seconds, from one hour to 30 days.
		#[arg(long, default_value_t = 86400)]
		older_than_seconds: u32,
		/// Most plans to take, the oldest first (1 to 256).
		#[arg(long, default_value_t = 100)]
		limit: u32,
		/// Remove the plans. Without this they are only listed.
		#[arg(long)]
		execute: bool,
	},
	/// Show how much detail each import has given for a system.
	Coverage {
		/// The game's number of the system.
		#[arg(long)]
		system_address: String,
		/// Most entries to show, one for each import and tier (1 to 100).
		#[arg(long, default_value_t = 100)]
		limit: u32,
	},
	/// Import a prepared extract. Systems that the catalog still has from it are skipped.
	Load {
		/// Directory of the prepared extract, with manifest.json and systems.jsonl.
		#[arg(long)]
		extract_dir: PathBuf,
	},
	/// Find landable bodies near a point that have a raw material, the nearest first.
	Search {
		/// JSON file with the center: x, y and z, the same within "coords", or a saved
		/// commander context with a confirmed location.
		#[arg(
			long,
			required_unless_present = "commander_server",
			conflicts_with = "commander_server"
		)]
		center_file: Option<PathBuf>,
		/// Address of the API server. The center is then the last confirmed position of
		/// the commander, even if it is old.
		#[arg(
			long,
			required_unless_present = "center_file",
			conflicts_with = "center_file",
			requires = "token_file"
		)]
		commander_server: Option<String>,
		/// File with the token to read from that server.
		#[arg(long, requires = "commander_server")]
		token_file: Option<PathBuf>,
		/// ID of the commander whose position is the center. Needed only if the
		/// server has several.
		#[arg(long, requires = "commander_server")]
		commander: Option<String>,
		/// Allow HTTP instead of HTTPS, which sends the token unprotected. Only for a
		/// trusted network.
		#[arg(long, requires = "commander_server")]
		allow_insecure_http: bool,
		/// Radius around the center in light-years, from 0 to 1000.
		#[arg(long, default_value_t = 150.0, allow_hyphen_values = true)]
		radius_ly: f64,
		/// Name of the raw material, as in the journal of the game.
		#[arg(long, default_value = "polonium")]
		material: String,
		/// Most bodies to show (1 to 100).
		#[arg(long, default_value_t = 50)]
		limit: u32,
		/// Also show how PostgreSQL ran the search. This runs it twice.
		#[arg(long)]
		explain: bool,
	},
}
fn now() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.unwrap_or_default()
		.as_secs()
}

fn confirmed_center_error(error: DecodeError) -> anyhow::Error {
	match error {
		DecodeError::MissingLocation => {
			anyhow::anyhow!("commander response has no confirmed location")
		}
		DecodeError::InvalidLocation | DecodeError::MissingCoordinates => anyhow::anyhow!(
			"confirmed commander location unavailable; no default or target location substituted"
		),
		DecodeError::WrongCoordinateCount
		| DecodeError::InvalidCoordinate(_)
		| DecodeError::NonFiniteCoordinates => error.into(),
	}
}

fn context_metadata(v: &Value, kind: &str, location: Option<&ConfirmedLocation<'_>>) -> Value {
	let fields = location.map(|location| location.fields);
	let source_age = location.map_or_default(|location| location.source_age);
	let receipt_age = location.map_or_default(|location| location.receipt_age);
	serde_json::json!({
		"kind":kind,
		"system_name":fields.and_then(|l|l.get("system_name")).and_then(Value::as_str),
		"system_address":fields.and_then(|l|l.get("system_address")).and_then(Value::as_str),
		"observed_at":location.and_then(|l|l.observed_at),
		"source_age_seconds":source_age.seconds(),
		"source_age_status":source_age.status(),
		"received_at_unix":location.and_then(|l|l.received_at_unix),
		"receipt_age_seconds":receipt_age.seconds(),
		"receipt_age_status":receipt_age.status(),
		"location_sequence":fields.and_then(|l|l.get("sequence")).and_then(Value::as_u64),
		"transport_gap":v.get("transport_gap").and_then(Value::as_bool),
		"warnings":v.get("warnings").and_then(Value::as_array),
		"policy":"last confirmed position accepted regardless of age; no live collector update required"
	})
}

fn center_file_value(v: &Value, current: u64) -> Result<(PositionLy, Value)> {
	match confirmed_location::decode(v, current) {
		Ok(location) => Ok((
			location.position,
			context_metadata(v, "center_file", Some(&location)),
		)),
		Err(DecodeError::MissingLocation) => {
			let center =
				serde_json::from_value::<PositionLy>(v.get("coords").unwrap_or(v).clone())?
					.validate()?;
			Ok((center, context_metadata(v, "center_file", None)))
		}
		Err(error) => Err(confirmed_center_error(error)),
	}
}

fn commander_center_value(v: &Value, current: u64) -> Result<(PositionLy, Value)> {
	let location = confirmed_location::decode(v, current).map_err(confirmed_center_error)?;
	Ok((
		location.position,
		context_metadata(v, "commander_api", Some(&location)),
	))
}

fn read_center(path: &PathBuf) -> Result<(PositionLy, Value)> {
	let mut bytes = Vec::new();
	File::open(path)
		.and_then(|file| {
			file.take(MAX_CONTEXT_BYTES as u64 + 1)
				.read_to_end(&mut bytes)
		})
		.with_context(|| format!("cannot read the center file {}", path.display()))?;
	ensure!(
		bytes.len() <= MAX_CONTEXT_BYTES,
		"the center file {} is larger than 1 MiB",
		path.display()
	);
	let v: Value = serde_json::from_slice(&bytes)?;
	center_file_value(&v, now())
}

fn commander_endpoint(
	server: &str,
	commander: Option<&str>,
	allow_http: bool,
) -> Result<reqwest::Url> {
	let server =
		edd_reader_client::server_url(server, allow_http).map_err(|error| match error {
			ServerUrlError::Parse(error) => {
				anyhow::Error::new(error).context("invalid commander server URL")
			}
			ServerUrlError::PrivateComponents => anyhow::anyhow!(
				"--commander-server must be an address without a user name, password, query or fragment"
			),
			ServerUrlError::Scheme => anyhow::anyhow!(
				"--commander-server must begin with https://; for HTTP in a trusted network, add --allow-insecure-http"
			),
		})?;
	let mut endpoint = server
		.join("/v1/commander/context")
		.context("invalid commander endpoint")?;
	if let Some(id) = commander {
		endpoint.query_pairs_mut().append_pair("commander", id);
	}
	Ok(endpoint)
}

async fn fetch_center(
	server: &str,
	commander: Option<&str>,
	token_file: &Path,
	allow_http: bool,
) -> Result<(PositionLy, Value)> {
	let endpoint = commander_endpoint(server, commander, allow_http)?;
	let token = edd_reader_client::read_token_file(token_file).map_err(|error| match error {
		TokenFileError::Open(error) => {
			anyhow::Error::new(error).context("cannot read commander token file")
		}
		TokenFileError::Read(error) => {
			anyhow::Error::new(error).context("invalid commander token file")
		}
		TokenFileError::TooLarge => anyhow::anyhow!("commander token file exceeds limit"),
		TokenFileError::Empty => anyhow::anyhow!("commander token file is empty"),
	})?;
	let client = edd_reader_client::client_builder()
		.connect_timeout(Duration::from_secs(5))
		.timeout(Duration::from_secs(10))
		.build()?;
	let mut response = client
		.get(endpoint)
		.bearer_auth(token.expose_secret())
		.send()
		.await
		.context("cannot ask the API server where the commander is")?;
	ensure!(
		response.status().is_success(),
		"the API server did not say where the commander is, but answered with HTTP {}",
		response.status()
	);
	ensure!(
		response
			.content_length()
			.is_none_or(|length| length <= MAX_CONTEXT_BYTES as u64),
		"commander context exceeds limit"
	);
	let mut bytes = Vec::new();
	while let Some(chunk) = response.chunk().await.context("read commander context")? {
		ensure!(
			bytes.len() + chunk.len() <= MAX_CONTEXT_BYTES,
			"commander context exceeds limit"
		);
		bytes.extend_from_slice(&chunk);
	}
	let v: Value = serde_json::from_slice(&bytes).context("invalid commander context JSON")?;
	commander_center_value(&v, now())
}
fn database_name(configured: Option<&str>) -> Result<&str> {
	let name = configured.unwrap_or("edda-dev");
	ensure!(
		!name.trim().is_empty() && !["postgres", "template0", "template1"].contains(&name),
		"the database must be Eddington's own, not postgres, template0 or template1"
	);
	Ok(name)
}

fn connect_options(database: &str) -> Result<PgConnectOptions> {
	// SQLx resolves pgpass at construction. Pass the final database through its
	// URL parser so it selects credentials after applying the dbname override.
	let mut url = reqwest::Url::parse("postgresql:///")?;
	url.query_pairs_mut().append_pair("dbname", database);
	Ok(url
		.as_str()
		.parse::<PgConnectOptions>()?
		.application_name("edd-catalog-cli"))
}

/// Runs one command. `command_line` includes the program name.
///
/// It connects to the database that `--database` or `PGDATABASE` names, or to `edda-dev`.
/// The other connection settings are those of PostgreSQL, such as `PGHOST` and a password
/// file.
///
/// It loads `.env` from the current directory into the process environment and starts its
/// own Tokio runtime, so call it before starting another runtime or thread. Wrong
/// arguments and `--help` end the process.
///
/// # Errors
/// Returns an error if the configuration is invalid or the selected command fails.
pub fn run_cli(command_line: Vec<std::ffi::OsString>) -> Result<()> {
	let env_file = Path::new(".env");
	if !edd_config::help_requested(&command_line) && env_file.try_exists()? {
		// Load before starting Tokio. Keep values out of dotenv parse errors.
		dotenvy::from_path(env_file).map_err(|error| match error {
			dotenvy::Error::Io(error) => anyhow::Error::new(error).context("could not load .env"),
			_ => anyhow::anyhow!("could not load .env: a line is invalid"),
		})?;
	}
	let args: Args = edd_config::parse_or_exit(edd_config::try_parse_profile_from(
		"edd-catalog-cli",
		Path::new(""),
		command_line,
		CONNECTION,
		|key| match key {
			"PGDATABASE" => std::env::var(key).ok().map(Into::into),
			_ => std::env::var_os(key),
		},
	))?;
	let database = database_name(args.database.as_deref())?;
	let options = connect_options(database)?;
	tokio::runtime::Builder::new_multi_thread()
		.enable_all()
		.build()?
		.block_on(run(args, options))
}

async fn get_system(
	db: &mut PgConnection,
	system_address: Option<String>,
	name: Option<String>,
	limit: u32,
) -> Result<Value> {
	let selector = if let Some(address) = system_address {
		edd_catalog::read::SystemSelector::Address {
			system_address: address.parse()?,
		}
	} else {
		edd_catalog::read::SystemSelector::Name {
			name: name.context("choose --system-address or --name")?,
		}
	};
	edd_catalog::read::read_system(db, &selector, limit).await
}

async fn get_body(db: &mut PgConnection, system: &str, game_body_id: u64) -> Result<Value> {
	let selector = edd_catalog::read::SystemSelector::Address {
		system_address: system.parse()?,
	};
	edd_catalog::read::read_body(db, &selector, edd_domain::GameBodyId(game_body_id)).await
}

async fn search_center(
	center_file: Option<PathBuf>,
	commander_server: Option<&str>,
	commander: Option<&str>,
	token_file: Option<PathBuf>,
	allow_insecure_http: bool,
) -> Result<(PositionLy, Value)> {
	if let Some(path) = center_file {
		read_center(&path)
	} else {
		fetch_center(
			commander_server.context("choose a center source")?,
			commander,
			&token_file.context("--commander-server requires --token-file")?,
			allow_insecure_http,
		)
		.await
	}
}

async fn run(args: Args, options: PgConnectOptions) -> Result<()> {
	ensure!(
		args.allow_unmeasured_resources_for_development
			|| !matches!(
				&args.command,
				Command::Ingest {
					command: edd_ingestion::operator::Command::Register { .. }
				}
			),
		"use \"eddington import-work register\", which checks the free disk space; only for development, --allow-unmeasured-resources-for-development allows this command"
	);
	let mut db = PgConnection::connect_with(&options)
		.await
		.with_context(|| {
			format!(
				"cannot connect to the database {}",
				options.get_database().unwrap_or_default()
			)
		})?;
	let value = execute(&mut db, args.command).await?;
	println!("{}", serde_json::to_string_pretty(&value)?);
	Ok(())
}

async fn execute(db: &mut PgConnection, command: Command) -> Result<Value> {
	Ok(match command {
		Command::Runtime { command } => edd_runtime::operator::execute(db, command).await?,
		Command::Cache { command } => edd_cache::operator::execute(db, command).await?,
		Command::Ingest { command } => edd_ingestion::operator::execute(db, command).await?,
		Command::ResumePositionPolicy {
			system_address,
			expected_generation,
		} => {
			let system = system_address.parse()?;
			let resumed =
				edd_catalog::resume_position_selection(db, system, expected_generation).await?;
			serde_json::to_value(resumed)?
		}
		Command::ReconcileExtract { extract_dir } => {
			serde_json::to_value(edd_catalog::reconcile_extract(db, &extract_dir).await?)?
		}
		Command::GetSystem {
			system_address,
			name,
			limit,
		} => get_system(db, system_address, name, limit).await?,
		Command::GetBody {
			system_address,
			game_body_id,
		} => get_body(db, &system_address, game_body_id).await?,
		Command::SelectPosition {
			system_address,
			artifact_key,
			expected_generation,
			reason,
		} => serde_json::to_value(
			edd_catalog::select_position(
				db,
				system_address.parse()?,
				&artifact_key,
				expected_generation,
				&reason,
			)
			.await?,
		)?,
		Command::PruneRetentionPlans {
			older_than_seconds,
			limit,
			execute,
		} => {
			let min_age = Duration::from_secs(older_than_seconds.into());
			let pruned = if execute {
				edd_catalog::retention::prune_plan_history(db, min_age, limit).await?
			} else {
				edd_catalog::retention::prunable_plan_history(db, min_age, limit).await?
			};
			serde_json::to_value(pruned)?
		}
		Command::Coverage {
			system_address,
			limit,
		} => edd_catalog::coverage_for_system(db, system_address.parse()?, limit).await?,
		Command::ConfigureReader => {
			edd_catalog::configure_material_reader(db).await?;
			serde_json::json!({"status":"configured","role":"edda_material_reader","scope":"public catalog SELECT only"})
		}
		Command::Migrate => {
			edd_runtime::migrate(db).await?;
			serde_json::json!({"migrations":edd_catalog::migration_versions(db).await?,"status":"applied"})
		}
		Command::Load { extract_dir } => {
			serde_json::to_value(edd_catalog::load_extract(db, &extract_dir).await?)?
		}
		Command::Search {
			center_file,
			commander_server,
			commander,
			token_file,
			allow_insecure_http,
			radius_ly,
			material,
			limit,
			explain,
		} => {
			let (center, context) = search_center(
				center_file,
				commander_server.as_deref(),
				commander.as_deref(),
				token_file,
				allow_insecure_http,
			)
			.await?;
			let query = edd_search::MaterialQuery::new(center, radius_ly, &material, limit);
			let page = if explain {
				edd_search::explain_material(db, &query).await?
			} else {
				edd_search::search_material(db, &query).await?
			};
			let mut result = serde_json::to_value(page)?;
			result["center_context"] = context;
			result
		}
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;
	use tokio::io::{AsyncReadExt, AsyncWriteExt};

	fn location() -> Value {
		json!({"confirmed_location":{"system_name":"Synthetic last location","system_address":"18446744073709551615","star_pos_ly":[1.0,-2.0,3.0],"observed_at":"1970-01-01T00:01:40Z","received_at_unix":110,"sequence":42},"transport_gap":false,"warnings":[]})
	}

	#[test]
	fn commander_center_retains_metadata_and_independent_ages() {
		let context = location();
		let (center, metadata) = commander_center_value(&context, 1000).unwrap();
		assert_eq!((center.x, center.y, center.z), (1.0, -2.0, 3.0));
		assert_eq!(
			metadata,
			json!({
				"kind":"commander_api",
				"system_name":"Synthetic last location",
				"system_address":"18446744073709551615",
				"observed_at":"1970-01-01T00:01:40Z",
				"source_age_seconds":900,
				"source_age_status":"known",
				"received_at_unix":110,
				"receipt_age_seconds":890,
				"receipt_age_status":"known",
				"location_sequence":42,
				"transport_gap":false,
				"warnings":[],
				"policy":"last confirmed position accepted regardless of age; no live collector update required"
			})
		);
	}

	#[test]
	fn commander_center_rejects_fallbacks_with_existing_diagnostics() {
		for (context, diagnostic) in [
			(
				json!({"target":{"star_pos_ly":[1,2,3]}, "coords":{"x":0,"y":0,"z":0}}),
				"commander response has no confirmed location",
			),
			(
				json!({"confirmed_location":null,"target":{"star_pos_ly":[0,0,0]}}),
				"confirmed commander location unavailable; no default or target location substituted",
			),
			(
				json!({"confirmed_location":{"star_pos_ly":[1,2]}}),
				"invalid confirmed position",
			),
			(
				json!({"confirmed_location":{"star_pos_ly":[1,"2",3]}}),
				"invalid y",
			),
		] {
			assert_eq!(
				commander_center_value(&context, 1000)
					.unwrap_err()
					.to_string(),
				diagnostic
			);
		}
	}

	#[test]
	fn center_file_accepts_explicit_coordinates_or_confirmed_context() {
		for context in [
			json!({"x":0,"y":0,"z":0}),
			json!({"coords":{"x":0,"y":0,"z":0}}),
		] {
			let (center, metadata) = center_file_value(&context, 1000).unwrap();
			assert_eq!((center.x, center.y, center.z), (0.0, 0.0, 0.0));
			assert_eq!(metadata["kind"], "center_file");
			assert_eq!(metadata["source_age_status"], "unknown");
			assert!(metadata["source_age_seconds"].is_null());
		}
		let (center, metadata) = center_file_value(&location(), 1000).unwrap();
		assert_eq!(center.y, -2.0);
		assert_eq!(metadata["source_age_seconds"], 900);
		center_file_value(
			&json!({"confirmed_location":null, "coords":{"x":0,"y":0,"z":0}}),
			1000,
		)
		.unwrap_err();
	}

	#[test]
	fn unknown_and_future_source_times_are_explicit_not_false_zero_age() {
		let mut context = location();
		for (source, status) in [
			(Value::Null, "unknown"),
			(json!("1970-01-01T00:16:41Z"), "future_timestamp"),
		] {
			context["confirmed_location"]["observed_at"] = source;
			let (_, metadata) = commander_center_value(&context, 1000).unwrap();
			assert!(metadata["source_age_seconds"].is_null());
			assert_eq!(metadata["source_age_status"], status);
			assert_eq!(metadata["receipt_age_seconds"], 890);
		}
	}

	#[test]
	fn center_sources_and_transport_policy_are_explicit() {
		commander_endpoint("http://127.0.0.1:8733", None, false).unwrap_err();
		commander_endpoint("http://user:secret@127.0.0.1:8733", None, true).unwrap_err();
		commander_endpoint("https://example.test?token=secret", None, false).unwrap_err();
		assert_eq!(
			commander_endpoint("http://127.0.0.1:8733", None, true)
				.unwrap()
				.path(),
			"/v1/commander/context"
		);
		assert!(
			Args::try_parse_from([
				"edd-catalog-cli",
				"search",
				"--center-file",
				"center.json",
				"--commander-server",
				"https://example.test",
				"--token-file",
				"token"
			])
			.is_err()
		);
		assert!(
			Args::try_parse_from([
				"edd-catalog-cli",
				"search",
				"--commander-server",
				"https://example.test"
			])
			.is_err()
		);
	}

	async fn mock_response(
		body: Vec<u8>,
		status: &'static str,
	) -> (String, tokio::task::JoinHandle<()>) {
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
		let address = listener.local_addr().unwrap();
		let task = tokio::spawn(async move {
			let (mut socket, _) = listener.accept().await.unwrap();
			let mut request = Vec::new();
			loop {
				let mut buffer = [0; 1024];
				let length = socket.read(&mut buffer).await.unwrap();
				if length == 0 {
					return;
				}
				request.extend_from_slice(&buffer[..length]);
				assert!(request.len() <= 8192);
				if request.windows(4).any(|part| part == b"\r\n\r\n") {
					break;
				}
			}
			let request = String::from_utf8(request).unwrap();
			assert!(request.starts_with("GET /v1/commander/context HTTP/1.1"));
			assert!(
				request
					.to_ascii_lowercase()
					.contains("authorization: bearer synthetic-test-token")
			);
			let header = format!(
				"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
				body.len()
			);
			let _ = socket.write_all(header.as_bytes()).await;
			let _ = socket.write_all(&body).await;
		});
		(format!("http://{address}"), task)
	}

	struct Token(PathBuf);
	impl Token {
		fn new() -> Self {
			static NEXT_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
			let suffix = SystemTime::now()
				.duration_since(UNIX_EPOCH)
				.unwrap()
				.as_nanos();
			let path = std::env::temp_dir().join(format!(
				"edd-catalog-token-{}-{suffix}-{}",
				std::process::id(),
				NEXT_TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
			));
			std::fs::write(&path, "synthetic-test-token\n").unwrap();
			Self(path)
		}
	}
	impl Drop for Token {
		fn drop(&mut self) {
			let _ = std::fs::remove_file(&self.0);
		}
	}

	#[tokio::test]
	async fn authenticated_fetch_accepts_last_known_location_without_a_live_update() {
		let token = Token::new();
		let (server, task) =
			mock_response(serde_json::to_vec(&location()).unwrap(), "200 OK").await;
		let (center, metadata) = fetch_center(&server, None, &token.0, true).await.unwrap();
		task.await.unwrap();
		assert_eq!(center.y, -2.0);
		assert_eq!(metadata["kind"], "commander_api");
		assert!(metadata["source_age_seconds"].as_u64().unwrap() > 1000);
		assert_eq!(metadata["location_sequence"], 42);
	}

	#[tokio::test]
	async fn server_errors_and_oversized_context_do_not_disclose_response_or_token() {
		let token = Token::new();
		let (server, task) =
			mock_response(b"private server error body".to_vec(), "401 Unauthorized").await;
		let error = fetch_center(&server, None, &token.0, true)
			.await
			.unwrap_err()
			.to_string();
		task.await.unwrap();
		assert!(error.contains("401"));
		assert!(
			!error.contains("private server error body") && !error.contains("synthetic-test-token")
		);
		let (server, task) = mock_response(vec![b'x'; MAX_CONTEXT_BYTES + 1], "200 OK").await;
		let error = fetch_center(&server, None, &token.0, true)
			.await
			.unwrap_err();
		assert!(error.to_string().contains("exceeds limit"), "{error:#}");
		task.await.unwrap();
	}
}

#[cfg(test)]
mod database_config_tests {
	use super::{connect_options, database_name};

	#[test]
	fn resolves_and_validates_database() {
		assert_eq!(database_name(None).unwrap(), "edda-dev");
		assert_eq!(database_name(Some("configured")).unwrap(), "configured");
		for name in ["", " ", "postgres", "template0", "template1"] {
			database_name(Some(name)).unwrap_err();
		}
	}

	#[test]
	fn passes_exact_database_to_sqlx() {
		let name = "test name&other=value/#";
		let options = connect_options(name).unwrap();
		assert_eq!(options.get_database(), Some(name));
	}
}

#[cfg(test)]
mod profile_tests {
	use super::*;

	fn parse(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<Args> {
		edd_config::try_parse_profile_from(
			"edd-catalog-cli",
			root,
			std::iter::once("edd-catalog-cli")
				.chain(args.iter().copied())
				.map(Into::into),
			CONNECTION,
			|key| {
				env.iter()
					.find(|(name, _)| *name == key)
					.map(|(_, value)| (*value).into())
			},
		)
	}

	#[test]
	fn management_database_precedence_uses_pgdatabase() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		let database = |args: &[&str], env: &[(&str, &str)]| {
			database_name(parse(root, args, env).unwrap().database.as_deref())
				.unwrap()
				.to_owned()
		};
		assert_eq!(database(&["migrate"], &[]), "edda-dev");

		std::fs::write(
			root.join("eddington.toml"),
			"[management]\ndatabase='profile_db'\n[catalog]\ndatabase='reader_db'",
		)
		.unwrap();
		assert_eq!(
			database(&["migrate"], &[("EDDINGTON_CATALOG_DATABASE", "other_db")]),
			"profile_db"
		);

		std::fs::write(root.join("config.toml"), "database='config_db'").unwrap();
		assert_eq!(database(&["migrate"], &[]), "config_db");
		std::fs::write(
			root.join("eddington.toml"),
			"[edd-catalog-cli]\ndatabase='app_db'\n[management]\ndatabase='profile_db'",
		)
		.unwrap();
		assert_eq!(database(&["migrate"], &[]), "app_db");
		let env = [("PGDATABASE", "env_db")];
		assert_eq!(database(&["migrate"], &env), "env_db");
		assert_eq!(
			database(&["--database", "cli_db", "migrate"], &env),
			"cli_db"
		);
	}

	#[test]
	fn example_profile_resolves_catalog_search_and_preserves_file_centers() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		std::fs::write(
			root.join("example.toml"),
			include_str!("../../eddington.example.toml"),
		)
		.unwrap();
		let args = parse(root, &["search", "--profile=example.toml"], &[]).unwrap();
		assert_eq!(args.database.as_deref(), Some("example_management_db"));
		match args.command {
			Command::Search {
				commander_server,
				token_file,
				allow_insecure_http,
				..
			} => {
				assert_eq!(commander_server.as_deref(), Some("http://127.0.0.1:8733"));
				assert_eq!(token_file, Some(root.join("path/to/reader.token")));
				assert!(allow_insecure_http);
			}
			_ => panic!("expected search"),
		}

		let args = parse(
			root,
			&[
				"--profile=example.toml",
				"search",
				"--center-file=center.json",
			],
			&[("EDDINGTON_READER_TOKEN_FILE", "env.token")],
		)
		.unwrap();
		match args.command {
			Command::Search {
				center_file,
				commander_server,
				token_file,
				allow_insecure_http,
				..
			} => {
				assert_eq!(center_file, Some(PathBuf::from("center.json")));
				assert!(commander_server.is_none() && token_file.is_none() && !allow_insecure_http);
			}
			_ => panic!("expected search"),
		}
	}

	#[test]
	fn catalog_search_accepts_existing_reader_flags_and_scoped_config() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		std::fs::write(
			root.join("eddington.toml"),
			include_str!("../../eddington.example.toml"),
		)
		.unwrap();
		std::fs::write(root.join("config.toml"), "commander_server='https://config.example.test'\ntoken_file='config.token'\nallow_insecure_http=false").unwrap();

		let args = parse(
			root,
			&["search", "--config=config.toml", "--token-file=cli.token"],
			&[("EDDINGTON_READER_TOKEN_FILE", "env.token")],
		)
		.unwrap();
		match args.command {
			Command::Search {
				commander_server,
				token_file,
				allow_insecure_http,
				..
			} => {
				assert_eq!(
					commander_server.as_deref(),
					Some("https://config.example.test")
				);
				assert_eq!(token_file, Some(PathBuf::from("cli.token")));
				assert!(!allow_insecure_http);
			}
			_ => panic!("expected search"),
		}
		parse(root, &["migrate"], &[]).unwrap();
		parse(
			root,
			&[
				"--no-config",
				"search",
				"--commander-server",
				"https://example.test",
				"--token-file",
				"cli.token",
			],
			&[],
		)
		.unwrap();
	}
}
