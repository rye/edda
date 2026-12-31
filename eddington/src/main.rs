//! The program `eddington`: one command for all parts of Eddington.
//!
//! Each part is a crate with its own command line. This program only looks at the first
//! word, and passes everything after it to that crate. So `eddington ui --help` shows the
//! options of the dashboard server, and the documentation of `edd-ui` explains them.
//! `eddington help ui` is the same.
//!
//! | Command | Crate | What it does |
//! |---|---|---|
//! | `ingest-api` | `edd-ingest-api` | Serves the API, and stores the journals that collectors send |
//! | `ui` | `edd-ui` | Serves the dashboard |
//! | `accounts` | `edd-accounts` | Sets up accounts, and helps people who can't sign in |
//! | `admin`, `journal-audit` | `edd-ingest-api` | Manages the API's tokens, and checks copied journals |
//! | `journal-projector` | `edd-journal-projector` | Copies a journal archive to PostgreSQL |
//! | `catalog` | `edd-catalog-cli` | Queries and manages the catalog of public game data |
//! | `import`, `import-work`, `broad-scan`, `region-prepare` | `edd-importer` | Prepares and imports data for the catalog |
//! | `cache-controller` | `edd-cache-controller` | Keeps the catalog filled where somebody needs it |
//! | `galaxy` | `edd-galaxy-sync` | Imports the galaxy and keeps it up to date |
//! | `galaxy-store` | `edd-galaxy-store` | Loads and maintains the tables of the galaxy |
//! | `galaxy-survey` | `edd-galaxy-model` | Reports whether galaxy data can be read, and what is unknown in it |
//! | `mcp`, `mcp-preflight` | `edd-mcp-server` | Lets an AI assistant ask Eddington questions |
//! | `events` | `edd-events-client` | Shows and speaks a commander's live events |
//! | `collector`, `collector-admin` | `edd-collector` | Sends the game's journal from the player's PC |
//!
//! `peer` is part of this program. It searches the galaxy of another Eddington.
//!
//! # Roles
//!
//! A server usually runs several parts together. `eddington run NAME` starts the parts of
//! a **role**, which the table `[roles]` in `eddington.toml` defines: the API, the
//! dashboard and a tunnel for the MCP server, or some of them. Without any argument the
//! program starts the role that is named as `default` there. `eddington roles list`
//! prints them. Roles need the feature `services`.
//!
//! # Features of the build
//!
//! Not every machine needs all commands. A player's PC needs only the feature
//! `collector`, with its two commands. The feature `clients` has `mcp`, `mcp-preflight`
//! and `events`. The feature `services` has these three and all the others except those
//! of `collector`. The default is `services` and `collector`.
use anyhow::Result;
use clap::Command;
use std::{ffi::OsString, process::ExitCode};

#[cfg(feature = "clients")]
mod launcher;
#[cfg(feature = "services")]
mod peer;
#[cfg(feature = "services")]
mod roles;

fn commands() -> Command {
	let app = Command::new("eddington")
		.about("Elite Dangerous journal and galaxy services")
		.version(concat!(
			env!("CARGO_PKG_VERSION"),
			" (",
			env!("EDDINGTON_BUILD_SHA"),
			")"
		))
		.subcommand_required(true);
	#[cfg(feature = "clients")]
	let app = app.subcommands([
		Command::new("mcp").about("Run Edwin over stdio or authenticated HTTP"),
		Command::new("mcp-preflight").about("Check Edwin's reader dependencies"),
		Command::new("events").about("Subscribe to commander events"),
	]);
	#[cfg(feature = "services")]
	let app = app.subcommands(
		[
			(
				"run",
				"Start a named role (bare eddington runs the configured default)",
			),
			("roles", "List configured roles with roles list"),
			("peer", "Search one configured peer catalog"),
			("ui", "Serve the bundled React dashboard"),
			(
				"ingest-api",
				"Serve journal ingestion and authenticated reads",
			),
			("accounts", "Manage dashboard accounts and sign-in"),
			("admin", "Manage API credentials and query private views"),
			("journal-audit", "Audit copied journal records"),
			("journal-projector", "Project journal records"),
			("catalog", "Query and manage the catalog"),
			("import", "Import a prepared source"),
			("import-work", "Manage import work"),
			("broad-scan", "Scan a source for candidate systems"),
			("region-prepare", "Prepare a bounded source region"),
			("cache-controller", "Manage catalog cache demand"),
			(
				"galaxy",
				"Run galaxy sync tools including worker, import, preflight and sizing",
			),
			("galaxy-store", "Load and maintain the typed galaxy schema"),
			("galaxy-survey", "Survey a galaxy source from stdin"),
		]
		.map(|(name, about)| Command::new(name).about(about)),
	);
	#[cfg(feature = "collector")]
	let app = app.subcommands([
		Command::new("collector").about("Forward journal records"),
		Command::new("collector-admin").about("Inspect a stopped collector"),
	]);
	app
}

fn main() -> Result<ExitCode> {
	let mut input: Vec<_> = std::env::args_os().skip(1).collect();
	#[cfg(feature = "clients")]
	if launcher::requested(&input) {
		input.insert(0, "eddington".into());
		input = launcher::translate(input)?;
	}
	if input.first().is_some_and(|arg| arg == "help") && input.len() > 1 {
		input.remove(0);
		input.push("--help".into());
	}
	#[cfg(feature = "services")]
	if input.is_empty()
		|| input.first().is_some_and(|arg| {
			arg == "run"
				|| arg == "roles"
				|| arg == "--config"
				|| arg.to_string_lossy().starts_with("--config=")
		}) {
		input.insert(0, "eddington".into());
		tokio::runtime::Runtime::new()?.block_on(roles::execute(input))?;
		return Ok(ExitCode::SUCCESS);
	}
	let matches = commands().get_matches_from(
		std::iter::once(OsString::from("eddington")).chain(input.first().cloned()),
	);
	let name = matches.subcommand_name().expect("required command");
	input[0] = format!("eddington {name}").into();
	#[cfg(feature = "services")]
	if name == "catalog" {
		edd_catalog_cli::run_cli(input)?;
		return Ok(ExitCode::SUCCESS);
	}
	tokio::runtime::Runtime::new()?.block_on(dispatch(name, input))
}

async fn dispatch(name: &str, input: Vec<OsString>) -> Result<ExitCode> {
	match name {
		#[cfg(feature = "collector")]
		"collector" => edd_collector::run_cli(input).await?,
		#[cfg(feature = "collector")]
		"collector-admin" => edd_collector::run_admin(input)?,
		#[cfg(feature = "services")]
		"peer" => peer::run(input).await?,
		#[cfg(feature = "services")]
		"ui" => {
			let settings = edd_config::parse_or_exit(edd_ui::Settings::parse_from(input))?;
			let (owner, stop) = tokio::sync::watch::channel(false);
			let mut signals = edd_eddn::ShutdownSignals::new()?;
			let server = settings.run(stop, None);
			tokio::pin!(server);
			tokio::select! {
				result=&mut server=>result?,
				signal=signals.recv()=>{ owner.send_replace(true);server.await?;signal?; }
			}
		}
		#[cfg(feature = "services")]
		"ingest-api" => {
			let settings = edd_config::parse_or_exit(edd_ingest_api::Settings::parse_from(input))?;
			roles::run_api(settings).await?;
		}
		#[cfg(feature = "clients")]
		"mcp" | "mcp-preflight" => {
			let mut input = input;
			if name == "mcp-preflight" {
				input.insert(1, "preflight".into());
			}
			edd_mcp_server::run_cli(input).await?;
		}
		#[cfg(feature = "clients")]
		"events" => edd_events_client::run_cli(input).await?,
		#[cfg(feature = "services")]
		"accounts" => edd_accounts::run_cli(input).await?,
		#[cfg(feature = "services")]
		"admin" => edd_ingest_api::run_admin(input).await?,
		#[cfg(feature = "services")]
		"journal-audit" => edd_ingest_api::run_audit(input)?,
		#[cfg(feature = "services")]
		"journal-projector" => edd_journal_projector::run_cli(input).await?,
		#[cfg(feature = "services")]
		"import" => edd_importer::run_cli(input).await?,
		#[cfg(feature = "services")]
		"import-work" => edd_importer::import_work::run_cli(input).await?,
		#[cfg(feature = "services")]
		"region-prepare" => edd_importer::prepare_region_cli(input).await?,
		#[cfg(feature = "services")]
		"broad-scan" => edd_importer::broad::run_cli(input).await?,
		#[cfg(feature = "services")]
		"cache-controller" => edd_cache_controller::run_cli(input).await?,
		#[cfg(feature = "services")]
		"galaxy" => return edd_galaxy_sync::run_cli(input).await,
		#[cfg(feature = "services")]
		"galaxy-store" => edd_galaxy_store::run_cli(input).await?,
		#[cfg(feature = "services")]
		"galaxy-survey" => edd_galaxy_model::survey::run_cli(input)?,
		_ => unreachable!("validated subcommand"),
	}
	Ok(ExitCode::SUCCESS)
}
