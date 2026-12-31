//! Local maintenance only; no database credentials, server startup or stdout secrets.
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::{
	fs::{File, OpenOptions},
	io::{Read, Write},
	path::{Path, PathBuf},
	time::Duration,
};

#[derive(Parser)]
#[command(about = "Create token files, and read what a running server knows about the commander")]
struct Args {
	#[command(subcommand)]
	command: Command,
}
#[derive(Subcommand)]
enum Command {
	/// Show what the commander has seen at construction sites: what each one still needs. Without
	/// a market or station, it is the site where the commander is docked.
	ReadConstruction {
		/// Address of the server.
		#[arg(long, default_value = "http://127.0.0.1:8733")]
		server: String,
		/// File with the token of the programs that read. Only its owner may have access to it.
		#[arg(long, default_value_os_t = PathBuf::from(edd_config::state_root(std::path::Path::new("."))).join("reader.token"))]
		token_file: PathBuf,
		/// Market ID of the construction site.
		#[arg(long, conflicts_with = "station_name")]
		market_id: Option<String>,
		/// Complete name of the construction site. Upper and lower case don't matter.
		#[arg(long)]
		station_name: Option<String>,
		/// The last report of one site, its earlier reports, or a list of all sites.
		#[arg(long, default_value = "latest", value_parser = ["latest", "history", "sites"])]
		view: String,
		/// Show only this commodity.
		#[arg(long)]
		commodity: Option<String>,
		/// Leave out what is already delivered. Only for the view latest.
		#[arg(long)]
		remaining_only: bool,
		/// Leave out reports that repeat the one before. Only for the view history.
		#[arg(long)]
		changes_only: bool,
		/// Continue the view history with the `next_before_sequence` of the last answer.
		#[arg(long)]
		before_sequence: Option<String>,
		/// Show the site as it was at this number of a journal record. Only for the view latest.
		#[arg(long, conflicts_with = "at_time")]
		at_sequence: Option<String>,
		/// Show the site as it was at this time, such as 2026-12-01T00:00:00Z. Only for the view
		/// latest.
		#[arg(long)]
		at_time: Option<String>,
		/// How many reports to show in the view history, from 1 to 100.
		#[arg(long, default_value_t = 25)]
		limit: usize,
		/// Allow a server without HTTPS. Only use this on your own computer or network: the token
		/// is sent unencrypted.
		#[arg(long)]
		allow_insecure_http: bool,
	},
	/// Create a file with a new random token, which only you can access. An existing file is not
	/// replaced, and the token is not printed.
	CreateToken {
		/// The file to create.
		path: PathBuf,
	},
	/// Show where the commander is, or with an option other facts.
	ReadCommander {
		/// Address of the server, such as `http://127.0.0.1:8733`.
		#[arg(long)]
		server: String,
		/// File with the token of the programs that read. Only its owner may have access to it.
		#[arg(long)]
		token_file: PathBuf,
		/// Show the materials instead.
		#[arg(long, conflicts_with = "opportunities")]
		inventory: bool,
		/// Show what is left to explore in the system instead.
		#[arg(long)]
		opportunities: bool,
		/// Allow a server without HTTPS. Only use this on your own computer or network: the token
		/// is sent unencrypted.
		#[arg(long)]
		allow_insecure_http: bool,
	},
}
fn create_token(path: &Path) -> Result<Value> {
	let parent = path
		.parent()
		.filter(|p| !p.as_os_str().is_empty())
		.unwrap_or_else(|| Path::new("."));
	let mut directory = std::fs::DirBuilder::new();
	directory.recursive(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::DirBuilderExt;
		directory.mode(0o700);
	}
	directory
		.create(parent)
		.context("cannot create the folder of the token file")?;
	let mut bytes = [0u8; 32];
	getrandom::fill(&mut bytes).context("cannot get random numbers from the system")?;
	let mut encoded = String::with_capacity(65);
	for byte in bytes {
		use std::fmt::Write;
		write!(encoded, "{byte:02x}")?;
	}
	encoded.push('\n');
	let mut options = OpenOptions::new();
	options.write(true).create_new(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.mode(0o600);
	}
	let mut file = options
		.open(path)
		.context("cannot create the token file. An existing file is never replaced")?;
	file.write_all(encoded.as_bytes())
		.context("cannot write the token file")?;
	file.sync_all()
		.context("cannot write the token file to the disk")?;
	#[cfg(unix)]
	{
		File::open(parent)?
			.sync_all()
			.context("cannot write the folder of the token file to the disk")?;
	}
	Ok(json!({"status":"created","secret_printed":false,"replaced_existing":false}))
}
fn credential(path: &Path) -> Result<String> {
	let file = File::open(path)
		.with_context(|| format!("cannot open the token file {}", path.display()))?;
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		ensure!(
			file.metadata()?.permissions().mode().trailing_zeros() >= 6,
			"other users may access the token file {}. Run chmod 600 on it",
			path.display()
		);
	}
	let mut value = String::new();
	file.take(4097)
		.read_to_string(&mut value)
		.context("cannot read the token file")?;
	ensure!(
		value.len() <= 4096,
		"the token file has more than 4,096 bytes"
	);
	let value = value.trim();
	ensure!(
		(24..=4096).contains(&value.len()) && value.bytes().all(|b| b > 32 && b < 127),
		"the token file must have 24 to 4,096 printable ASCII characters, without spaces"
	);
	Ok(value.into())
}
async fn read_commander(
	server: &str,
	token_file: &Path,
	inventory: bool,
	opportunities: bool,
	allow_http: bool,
) -> Result<Value> {
	let endpoint = if inventory {
		"/v1/commander/inventory"
	} else if opportunities {
		"/v1/commander/opportunities"
	} else {
		"/v1/commander/context"
	};
	read_private(server, token_file, allow_http, endpoint, None).await
}
const LIMIT: usize = 1024 * 1024;

async fn read_private(
	server: &str,
	token_file: &Path,
	allow_http: bool,
	endpoint: &str,
	query: Option<&edd_domain::query::ConstructionQuery>,
) -> Result<Value> {
	let base =
		reqwest::Url::parse(server).context("the address of the server is not a valid URL")?;
	ensure!(
		base.username().is_empty()
			&& base.password().is_none()
			&& base.query().is_none()
			&& base.fragment().is_none(),
		"the address of the server must not have a user, a password, a query or a fragment"
	);
	ensure!(
		base.scheme() == "https" || (allow_http && base.scheme() == "http"),
		"the address of the server must begin with https://; for HTTP in a trusted network, add --allow-insecure-http"
	);
	let client = reqwest::Client::builder()
		.connect_timeout(Duration::from_secs(2))
		.timeout(Duration::from_secs(10))
		.redirect(reqwest::redirect::Policy::none())
		.build()?;
	let mut request = client
		.get(base.join(endpoint)?)
		.bearer_auth(credential(token_file)?);
	if let Some(query) = query {
		request = request.query(query);
	}
	let mut response = request
		.send()
		.await
		.map_err(reqwest::Error::without_url)
		.context("cannot reach the server")?;
	ensure!(
		response.status().is_success(),
		"the server answered with HTTP {} instead of a result. What else it said is not shown",
		response.status()
	);
	ensure!(
		response.content_length().is_none_or(|n| n <= LIMIT as u64),
		"the answer of the server is larger than 1 MiB"
	);
	let mut bytes = Vec::new();
	while let Some(chunk) = response
		.chunk()
		.await
		.map_err(reqwest::Error::without_url)
		.context("the answer of the server was interrupted")?
	{
		ensure!(
			bytes.len() + chunk.len() <= LIMIT,
			"the answer of the server is larger than 1 MiB"
		);
		bytes.extend_from_slice(&chunk);
	}
	serde_json::from_slice(&bytes).context("the answer of the server is not valid JSON")
}
/// Runs the command `eddington admin`, and prints the result as JSON.
///
/// It has these subcommands:
///
/// - `create-token` creates a file with a new random token, which only its owner can
///   access. It never replaces a file, and does not print the token.
/// - `read-commander` asks a running server for the state of the commander.
/// - `read-construction` asks a running server for what the commander has seen at
///   construction sites.
///
/// The last two need the token file of the readers. They refuse a server without HTTPS,
/// unless the command line allows it. `input` begins with the name of the program. For
/// `--help` or a wrong command line, the function prints the text and ends the process.
///
/// # Errors
///
/// Returns an error if the file cannot be created or read, or if the server cannot be
/// reached, refuses the request or sends an answer that is too large.
pub async fn run_admin(input: Vec<std::ffi::OsString>) -> Result<()> {
	let value = match Args::parse_from(input).command {
		Command::ReadConstruction {
			server,
			token_file,
			market_id,
			station_name,
			view,
			commodity,
			remaining_only,
			changes_only,
			before_sequence,
			at_sequence,
			at_time,
			limit,
			allow_insecure_http,
		} => {
			let query = edd_domain::query::ConstructionQuery {
				market_id,
				station_name,
				view: Some(view),
				commodity,
				remaining_only,
				changes_only,
				before_sequence,
				at_sequence,
				at_time,
				limit: Some(limit),
			};
			read_private(
				&server,
				&token_file,
				allow_insecure_http,
				"/v1/commander/construction",
				Some(&query),
			)
			.await?
		}
		Command::CreateToken { path } => create_token(&path)?,
		Command::ReadCommander {
			server,
			token_file,
			inventory,
			opportunities,
			allow_insecure_http,
		} => {
			read_commander(
				&server,
				&token_file,
				inventory,
				opportunities,
				allow_insecure_http,
			)
			.await?
		}
	};
	println!("{}", serde_json::to_string_pretty(&value)?);
	Ok(())
}
