//! The service `eddington cache-controller`, which asks for details in the material
//! catalog where somebody needs them.
//!
//! The *material catalog* is the PostgreSQL schema `edda_catalog`, with the bodies and
//! raw materials of some systems. The documentation of the program `eddington` explains how
//! it differs from the schema `galaxy`, with which this service has nothing to do.
//!
//! This crate is only the running program, and [`run_cli`] is all that others can use.
//! The rules are in the crate `edd-cache`, whose page explains the terms. Programs that
//! want details about an area ask the service through `edd-cache-client`.
//!
//! # What it does
//!
//! - It accepts such requests, called *demands*, over HTTP. It listens only on the
//!   computer that it runs on, by default at `127.0.0.1:8736`. For programs on other
//!   computers, put a proxy with TLS in front of it.
//! - Every few seconds it does one *pass*. If it was given an *interest server*, which is
//!   the API server `edd-ingest-api`, it first asks that roughly where the commander is.
//!   Then it adds import jobs for the systems that need details. The report of each pass
//!   goes to standard error, as a line of JSON.
//!
//! **It gets no data from outside.** If no registered extract has the systems of a job,
//! the job waits until somebody registers one, and fails if none comes in time. The page
//! of `edd-catalog` says how to do that. A worker, `eddington import-work work`, carries
//! the jobs out.
//!
//! The service also deletes no details. An operator does that with `eddington catalog
//! cache`.
//!
//! # Before the first start
//!
//! The database needs the tables of the cache and a policy: `eddington catalog cache
//! migrate` and `eddington catalog cache configure`. The service refuses to start without
//! a policy. It also refuses a database login with more rights than it needs.
//!
//! Each client of the service, and the service at the interest server, needs a token.
//! The options for the files with them are in `eddington cache-controller --help`. The API
//! server has such a token for each commander, in the setting `interest_token_file`. Use
//! that of the commander in the policy.
use anyhow::{Context, Result, ensure};
use clap::Parser;
use edd_cache_client::InterestClient;
use edd_pg_session::CauseLog;
use sqlx::{
	PgPool,
	postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{
	fs::File,
	io::Read,
	net::SocketAddr,
	path::{Path, PathBuf},
	time::Duration,
};
use tokio::sync::watch;

#[derive(Parser)]
#[command(
	about = "Ask for details in the material catalog where the commander or another program needs them"
)]
struct Args {
	/// Database with the material catalog.
	#[arg(long, default_value = "edda-dev")]
	database: String,
	/// Address to listen on. It must be a loopback address.
	#[arg(long, default_value = "127.0.0.1:8736")]
	bind: SocketAddr,
	/// File with the token that clients must send with a demand (24 to 4096 characters).
	#[arg(long)]
	demand_token_file: PathBuf,
	/// Name under which demands with this token are counted. The policy limits them by
	/// name.
	#[arg(long, default_value = "local-mcp")]
	principal_id: String,
	/// Address of the API server to ask roughly where the commander is. Without it, the
	/// area around the commander is not updated.
	#[arg(long, requires = "interest_token_file")]
	interest_server: Option<String>,
	/// File with the token for that server. It must differ from the demand token.
	#[arg(long, requires = "interest_server")]
	interest_token_file: Option<PathBuf>,
	/// Allow HTTP for an interest server on this computer. Otherwise HTTPS is required.
	#[arg(long)]
	allow_loopback_http: bool,
	/// Seconds between two passes.
	#[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u32).range(1..=60))]
	tick_seconds: u32,
	/// Start even if the database login has more rights than the service needs. Only for
	/// development in a database of its own.
	#[arg(long)]
	allow_operator_credentials_for_development: bool,
}
fn secret(path: &Path) -> Result<String> {
	let mut raw = String::new();
	File::open(path)
		.and_then(|file| file.take(4097).read_to_string(&mut raw))
		.with_context(|| format!("cannot read the token file {}", path.display()))?;
	ensure!(
		raw.len() <= 4096,
		"the token file {} is larger than 4096 bytes",
		path.display()
	);
	let token = raw.trim();
	ensure!(
		(24..=4096).contains(&token.len()) && !token.chars().any(char::is_control),
		"the token file {} must have a token of 24 to 4096 characters on one line",
		path.display()
	);
	Ok(token.into())
}
/// The work that the service does by itself, beside answering requests.
struct Background {
	/// Asks the API server where the commander is, if there is one to ask.
	client: Option<InterestClient>,
	pool: PgPool,
	tick_seconds: u32,
	interest: CauseLog,
	passes: CauseLog,
}
impl Background {
	/// Makes a pass at once and then every `tick_seconds`, until told to stop. A pass that
	/// runs at that moment is dropped.
	async fn run(self, mut stop: watch::Receiver<bool>) {
		let mut interval = tokio::time::interval(Duration::from_secs(u64::from(self.tick_seconds)));
		interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
		loop {
			tokio::select! {
				_ = stop.changed() => break,
				_ = interval.tick() => {}
			}
			let result = tokio::select! {
				_ = stop.changed() => break,
				result = self.pass() => result,
			};
			match result {
				Ok(()) => {
					self.passes.succeeded();
				}
				Err(error) => {
					if let Some(cause) = self.passes.failed(&error) {
						eprintln!(
							"warning: a pass of the cache controller failed; trying again every {} seconds: {cause}",
							self.tick_seconds
						);
					}
				}
			}
		}
	}

	/// Notes where the commander is, and then brings the cache up to date for that. If the
	/// API server doesn't answer, the place from before stays.
	async fn pass(&self) -> Result<()> {
		if let Some(client) = &self.client {
			match client.read().await {
				Ok(interest) => {
					self.interest.succeeded();
					edd_cache::update_interest(&mut *self.pool.acquire().await?, &interest).await?;
				}
				Err(error) => {
					if let Some(cause) = self.interest.failed(&error) {
						eprintln!(
							"warning: cannot ask the API server where the commander is; trying again every {} seconds: {cause}",
							self.tick_seconds
						);
					}
				}
			}
		}
		let result = edd_cache::tick(&mut *self.pool.acquire().await?).await?;
		eprintln!("{}", serde_json::to_string(&result)?);
		Ok(())
	}
}
/// Runs the service until Ctrl-C.
///
/// `input` is the whole command line, including the program name. The connection settings
/// beside `--database` are those of PostgreSQL, such as `PGHOST`. Wrong arguments and
/// `--help` end the process.
///
/// If a pass fails, for example because the interest server does not answer, the service
/// reports it to standard error and goes on.
///
/// # Errors
/// Returns an error if the service can't start, for example because of an unusable token
/// file, a login with too many rights, a missing policy or an address in use.
pub async fn run_cli(input: Vec<std::ffi::OsString>) -> Result<()> {
	let args = Args::parse_from(input);
	ensure!(
		args.bind.ip().is_loopback(),
		"--bind must be an address of this computer only, such as 127.0.0.1:8736"
	);
	ensure!(
		!["postgres", "template0", "template1"].contains(&args.database.as_str()),
		"the database must be Eddington's own, not postgres, template0 or template1"
	);
	let token = secret(&args.demand_token_file)?;
	let client = if let Some(server) = args.interest_server {
		let interest_token = secret(
			args.interest_token_file
				.as_deref()
				.context("--interest-server needs --interest-token-file")?,
		)?;
		ensure!(
			interest_token != token,
			"--interest-token-file and --demand-token-file must have different tokens"
		);
		Some(InterestClient::new(
			&server,
			interest_token,
			args.allow_loopback_http,
		)?)
	} else {
		None
	};
	let pool = PgPoolOptions::new()
		.max_connections(2)
		.acquire_timeout(Duration::from_millis(500))
		.connect_with(
			PgConnectOptions::new()
				.database(&args.database)
				.application_name("edd-cache-controller")
				.options([("search_path", "pg_catalog,public")]),
		)
		.await?;
	if !args.allow_operator_credentials_for_development {
		edd_runtime::verify_cache_service(&mut *pool.acquire().await?).await?;
	}
	let (policy, _) = edd_cache::read_policy(&mut *pool.acquire().await?).await?;
	let scope = edd_cache::AuthScope::authenticated(args.principal_id, policy.commander_id)?;
	let app = edd_cache::http::router(pool.clone(), scope, &token).await?;
	let (shutdown, stopped) = watch::channel(false);
	let background = Background {
		client,
		pool: pool.clone(),
		tick_seconds: args.tick_seconds,
		interest: CauseLog::default(),
		passes: CauseLog::default(),
	};
	let background = tokio::spawn(background.run(stopped));
	let listener = tokio::net::TcpListener::bind(args.bind).await?;
	let address = listener.local_addr()?;
	if args.allow_operator_credentials_for_development {
		eprintln!(
			"warning: the cache controller is listening on http://{address} without a check of its database login, because of --allow-operator-credentials-for-development"
		);
	} else {
		eprintln!("The cache controller is listening on http://{address}");
	}
	axum::serve(listener, app)
		.with_graceful_shutdown(async move {
			let _ = tokio::signal::ctrl_c().await;
			shutdown.send_replace(true);
		})
		.await?;
	let _ = tokio::time::timeout(Duration::from_secs(5), background).await;
	pool.close().await;
	Ok(())
}
