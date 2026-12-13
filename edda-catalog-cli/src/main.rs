use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use edda_domain::PositionLy;
use edda_domain::confirmed_location::{self, ConfirmedLocation, DecodeError};
use edda_reader_client::{ServerUrlError, TokenFileError};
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
const CONNECTION: edda_config::Bindings<'static> = edda_config::Bindings {
	root: &[edda_config::MANAGEMENT_DATABASE],
	subcommand: Some(edda_config::SubcommandBindings {
		name: "search",
		bindings: &[
			edda_config::READER_SERVER.with_flag("commander-server"),
			edda_config::READER_TOKEN,
			edda_config::READER_HTTP,
		],
		opt_out_flag: "center-file",
	}),
};

#[derive(Parser)]
#[command(about = "Edda sample PostgreSQL migrations, loading and read-only material search")]
struct Args {
	/// Target database; defaults to PGDATABASE, then edda-dev.
	#[arg(long)]
	database: Option<String>,
	/// Explicit legacy registration bypass for isolated development only.
	#[arg(long, global = true)]
	allow_unmeasured_resources_for_development: bool,
	#[command(subcommand)]
	command: Command,
}
#[derive(Subcommand)]
enum Command {
	Migrate,
	Runtime {
		#[command(subcommand)]
		command: edda_runtime::operator::Command,
	},
	/// Private cache policy, bounded demand and retention operator ports.
	Cache {
		#[command(subcommand)]
		command: edda_cache::operator::Command,
	},
	/// Operator-only bounded public ingestion and durable job maintenance.
	Ingest {
		#[command(subcommand)]
		command: edda_ingestion::operator::Command,
	},
	/// Operator-only: configure the restricted public catalog reader role.
	ConfigureReader,
	/// Explicitly reprocess quarantined public identities after exact aliases are known.
	ReconcileExtract {
		#[arg(long)]
		extract_dir: PathBuf,
	},
	GetSystem {
		#[arg(long, conflicts_with = "name")]
		system_address: Option<String>,
		#[arg(long, conflicts_with = "system_address")]
		name: Option<String>,
		#[arg(long, default_value_t = 20)]
		limit: u32,
	},
	GetBody {
		#[arg(long)]
		system_address: String,
		#[arg(long)]
		game_body_id: u64,
	},
	/// Select existing public coordinate evidence with a generation check and audit reason.
	SelectPosition {
		#[arg(long)]
		system_address: String,
		#[arg(long)]
		artifact_key: String,
		#[arg(long)]
		expected_generation: i64,
		#[arg(long)]
		reason: String,
	},
	ResumePositionPolicy {
		#[arg(long)]
		system_address: String,
		#[arg(long)]
		expected_generation: i64,
	},
	/// Bounded operator maintenance; defaults to a dry run and keeps recent receipts.
	PruneRetentionPlans {
		#[arg(long, default_value_t = 86400)]
		older_than_seconds: u32,
		#[arg(long, default_value_t = 100)]
		limit: u32,
		#[arg(long)]
		execute: bool,
	},
	/// Read source-relative retained tiers for one public system address.
	Coverage {
		#[arg(long)]
		system_address: String,
		#[arg(long, default_value_t = 100)]
		limit: u32,
	},
	Load {
		#[arg(long)]
		extract_dir: PathBuf,
	},
	Search {
		#[arg(
			long,
			required_unless_present = "commander_server",
			conflicts_with = "commander_server"
		)]
		center_file: Option<PathBuf>,
		/// Use the last confirmed private commander position, including when old/offline.
		#[arg(
			long,
			required_unless_present = "center_file",
			conflicts_with = "center_file",
			requires = "token_file"
		)]
		commander_server: Option<String>,
		#[arg(long, requires = "commander_server")]
		token_file: Option<PathBuf>,
		/// Explicit trusted-LAN development opt-in; otherwise HTTPS is required.
		#[arg(long, requires = "commander_server")]
		allow_insecure_http: bool,
		#[arg(long, default_value_t = 150.0, allow_hyphen_values = true)]
		radius_ly: f64,
		#[arg(long, default_value = "polonium")]
		material: String,
		#[arg(long, default_value_t = 50)]
		limit: u32,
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

fn confirmed_center_error(error: &DecodeError) -> anyhow::Error {
	match error {
		DecodeError::MissingLocation => {
			anyhow::anyhow!("commander response has no confirmed location")
		}
		DecodeError::InvalidLocation | DecodeError::MissingCoordinates => anyhow::anyhow!(
			"confirmed commander location unavailable; no default or target location substituted"
		),
		DecodeError::WrongCoordinateCount => anyhow::anyhow!("invalid confirmed position"),
		DecodeError::InvalidCoordinate(axis) => anyhow::anyhow!("invalid {axis}"),
		DecodeError::NonFiniteCoordinates => anyhow::anyhow!("non-finite coordinates"),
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
		Err(error) => Err(confirmed_center_error(&error)),
	}
}

fn commander_center_value(v: &Value, current: u64) -> Result<(PositionLy, Value)> {
	let location =
		confirmed_location::decode(v, current).map_err(|error| confirmed_center_error(&error))?;
	Ok((
		location.position,
		context_metadata(v, "commander_api", Some(&location)),
	))
}

fn read_center(path: &PathBuf) -> Result<(PositionLy, Value)> {
	let mut bytes = Vec::new();
	File::open(path)?
		.take(MAX_CONTEXT_BYTES as u64 + 1)
		.read_to_end(&mut bytes)?;
	ensure!(
		bytes.len() <= MAX_CONTEXT_BYTES,
		"center metadata too large"
	);
	let v: Value = serde_json::from_slice(&bytes)?;
	center_file_value(&v, now())
}

fn commander_endpoint(server: &str, allow_http: bool) -> Result<reqwest::Url> {
	let server =
		edda_reader_client::server_url(server, allow_http).map_err(|error| match error {
			ServerUrlError::Parse(error) => {
				anyhow::Error::new(error).context("invalid commander server URL")
			}
			ServerUrlError::PrivateComponents => anyhow::anyhow!(
				"commander server URL must not contain credentials, query or fragment"
			),
			ServerUrlError::Scheme => anyhow::anyhow!(
				"commander server requires HTTPS; trusted-LAN HTTP needs --allow-insecure-http"
			),
		})?;
	server
		.join("/v1/commander/context")
		.context("invalid commander endpoint")
}

async fn fetch_center(
	server: &str,
	token_file: &Path,
	allow_http: bool,
) -> Result<(PositionLy, Value)> {
	let endpoint = commander_endpoint(server, allow_http)?;
	let token = edda_reader_client::read_token_file(token_file).map_err(|error| match error {
		TokenFileError::Open(error) => {
			anyhow::Error::new(error).context("cannot read commander token file")
		}
		TokenFileError::Read(error) => {
			anyhow::Error::new(error).context("invalid commander token file")
		}
		TokenFileError::TooLarge => anyhow::anyhow!("commander token file exceeds limit"),
		TokenFileError::Empty => anyhow::anyhow!("commander token file is empty"),
	})?;
	let client = edda_reader_client::client_builder()
		.connect_timeout(Duration::from_secs(5))
		.timeout(Duration::from_secs(10))
		.build()?;
	let mut response = client
		.get(endpoint)
		.bearer_auth(token.expose_secret())
		.send()
		.await
		.context("commander context request failed")?;
	ensure!(
		response.status().is_success(),
		"commander context returned HTTP {}; no response payload logged",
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
		"use a dedicated Edda database"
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
		.application_name("edda-sample"))
}

fn main() -> Result<()> {
	let command_line: Vec<_> = std::env::args_os().collect();
	let env_file = std::path::Path::new(".env");
	if !edda_config::help_requested(&command_line) && env_file.try_exists()? {
		// Load before starting Tokio. Keep values out of dotenv parse errors.
		dotenvy::from_path(env_file).map_err(|_| anyhow::anyhow!("could not load .env"))?;
	}
	let args: Args = edda_config::parse_or_exit(edda_config::try_parse_profile_from(
		"edda-catalog-cli",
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
		edda_catalog::read::SystemSelector::Address {
			system_address: address.parse()?,
		}
	} else {
		edda_catalog::read::SystemSelector::Name {
			name: name.context("choose --system-address or --name")?,
		}
	};
	edda_catalog::read::read_system(db, &selector, limit).await
}

async fn search_center(
	center_file: Option<PathBuf>,
	commander_server: Option<&str>,
	token_file: Option<PathBuf>,
	allow_insecure_http: bool,
) -> Result<(PositionLy, Value)> {
	if let Some(path) = center_file {
		read_center(&path)
	} else {
		fetch_center(
			commander_server.context("choose a center source")?,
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
					command: edda_ingestion::operator::Command::Register { .. }
				}
			),
		"measured registration requires edda-import-work register with resource options; the catalog CLI alias requires --allow-unmeasured-resources-for-development"
	);
	let mut db = PgConnection::connect_with(&options)
		.await
		.context("connect to dedicated Edda database")?;
	let value = execute(&mut db, args.command).await?;
	println!("{}", serde_json::to_string_pretty(&value)?);
	Ok(())
}

async fn execute(db: &mut PgConnection, command: Command) -> Result<Value> {
	Ok(match command {
		Command::Runtime { command } => edda_runtime::operator::execute(db, command).await?,
		Command::Cache { command } => edda_cache::operator::execute(db, command).await?,
		Command::Ingest { command } => edda_ingestion::operator::execute(db, command).await?,
		Command::ResumePositionPolicy {
			system_address,
			expected_generation,
		} => {
			edda_catalog::resume_position_selection(
				db,
				system_address.parse()?,
				expected_generation,
			)
			.await?
		}
		Command::ReconcileExtract { extract_dir } => {
			edda_catalog::reconcile_extract(db, &extract_dir).await?
		}
		Command::GetSystem {
			system_address,
			name,
			limit,
		} => get_system(db, system_address, name, limit).await?,
		Command::GetBody {
			system_address,
			game_body_id,
		} => {
			edda_catalog::read::read_body(
				db,
				&edda_catalog::read::SystemSelector::Address {
					system_address: system_address.parse()?,
				},
				edda_domain::GameBodyId(game_body_id),
			)
			.await?
		}
		Command::SelectPosition {
			system_address,
			artifact_key,
			expected_generation,
			reason,
		} => {
			edda_catalog::select_position(
				db,
				system_address.parse()?,
				&artifact_key,
				expected_generation,
				&reason,
			)
			.await?
		}
		Command::PruneRetentionPlans {
			older_than_seconds,
			limit,
			execute,
		} => {
			edda_catalog::retention::prune_plan_history(db, older_than_seconds, limit, !execute)
				.await?
		}
		Command::Coverage {
			system_address,
			limit,
		} => edda_catalog::coverage_for_system(db, system_address.parse()?, limit).await?,
		Command::ConfigureReader => {
			edda_catalog::configure_material_reader(db).await?;
			serde_json::json!({"status":"configured","role":"edda_material_reader","scope":"public catalog SELECT only"})
		}
		Command::Migrate => {
			edda_runtime::migrate(db).await?;
			serde_json::json!({"migrations":edda_catalog::migration_versions(db).await?,"status":"applied"})
		}
		Command::Load { extract_dir } => edda_catalog::load_extract(db, &extract_dir).await?,
		Command::Search {
			center_file,
			commander_server,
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
				token_file,
				allow_insecure_http,
			)
			.await?;
			let mut result =
				edda_search::search_material(db, center, radius_ly, &material, limit, explain)
					.await?;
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
		assert!(
			center_file_value(
				&json!({"confirmed_location":null, "coords":{"x":0,"y":0,"z":0}}),
				1000,
			)
			.is_err()
		);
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
		assert!(commander_endpoint("http://127.0.0.1:8733", false).is_err());
		assert!(commander_endpoint("http://user:secret@127.0.0.1:8733", true).is_err());
		assert!(commander_endpoint("https://example.test?token=secret", false).is_err());
		assert_eq!(
			commander_endpoint("http://127.0.0.1:8733", true)
				.unwrap()
				.path(),
			"/v1/commander/context"
		);
		assert!(
			Args::try_parse_from([
				"edda-catalog-cli",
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
				"edda-catalog-cli",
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
				"edda-catalog-token-{}-{suffix}-{}",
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
		let (center, metadata) = fetch_center(&server, &token.0, true).await.unwrap();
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
		let error = fetch_center(&server, &token.0, true)
			.await
			.unwrap_err()
			.to_string();
		task.await.unwrap();
		assert!(error.contains("401"));
		assert!(
			!error.contains("private server error body") && !error.contains("synthetic-test-token")
		);
		let (server, task) = mock_response(vec![b'x'; MAX_CONTEXT_BYTES + 1], "200 OK").await;
		let error = fetch_center(&server, &token.0, true).await.unwrap_err();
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
			assert!(database_name(Some(name)).is_err());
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
		edda_config::try_parse_profile_from(
			"edda-catalog-cli",
			root,
			std::iter::once("edda-catalog-cli")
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
			root.join("edda.toml"),
			"[management]\ndatabase='profile_db'\n[catalog]\ndatabase='reader_db'",
		)
		.unwrap();
		assert_eq!(
			database(&["migrate"], &[("EDDA_CATALOG_DATABASE", "other_db")]),
			"profile_db"
		);

		std::fs::write(root.join("config.toml"), "database='config_db'").unwrap();
		assert_eq!(database(&["migrate"], &[]), "config_db");
		std::fs::write(
			root.join("edda.toml"),
			"[edda-catalog-cli]\ndatabase='app_db'\n[management]\ndatabase='profile_db'",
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
			include_str!("../../edda.example.toml"),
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
			&[("EDDA_READER_TOKEN_FILE", "env.token")],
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
			root.join("edda.toml"),
			include_str!("../../edda.example.toml"),
		)
		.unwrap();
		std::fs::write(root.join("config.toml"), "commander_server='https://config.example.test'\ntoken_file='config.token'\nallow_insecure_http=false").unwrap();

		let args = parse(
			root,
			&["search", "--config=config.toml", "--token-file=cli.token"],
			&[("EDDA_READER_TOKEN_FILE", "env.token")],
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
		assert!(parse(root, &["migrate"], &[]).is_ok());
		assert!(
			parse(
				root,
				&[
					"--no-config",
					"search",
					"--commander-server",
					"https://example.test",
					"--token-file",
					"cli.token"
				],
				&[]
			)
			.is_ok()
		);
	}
}
