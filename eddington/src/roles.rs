//! Role composition is opt-in. A direct command never needs a role definition.
use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use std::{
	collections::BTreeMap,
	ffi::OsString,
	net::SocketAddr,
	path::{Path, PathBuf},
};
use tokio::sync::watch;

#[derive(Parser)]
#[command(
	name = "eddington",
	about = "Run a named service role or the configured default"
)]
struct Options {
	/// Override the discovered shared TOML file.
	#[arg(long, global = true)]
	config: Option<PathBuf>,
	#[command(subcommand)]
	action: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
	/// Start one configured role.
	Run { role: String },
	/// Show configured roles.
	Roles {
		#[command(subcommand)]
		action: Listing,
	},
}

#[derive(Subcommand)]
enum Listing {
	List,
}

#[derive(Deserialize)]
struct File {
	roles: Roles,
	#[serde(default)]
	databases: BTreeMap<String, ConnectionProfile>,
}

#[derive(Deserialize)]
struct Roles {
	default: Option<String>,
	#[serde(flatten)]
	named: BTreeMap<String, Role>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Role {
	components: Vec<String>,
	api_bind: Option<SocketAddr>,
	ui_bind: Option<SocketAddr>,
	galaxy_profile: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConnectionProfile {
	database: String,
	user: String,
	host: Option<String>,
	port: Option<u16>,
}

fn load(path: &Path) -> Result<File> {
	use std::io::Read;
	let mut bytes = Vec::new();
	std::fs::File::open(path)
		.context("cannot open role configuration")?
		.take(65537)
		.read_to_end(&mut bytes)?;
	ensure!(bytes.len() <= 65536, "role configuration exceeds 64 KiB");
	// Do not propagate TOML diagnostics, which include the input line.
	let source = std::str::from_utf8(&bytes).context("role configuration must be UTF-8")?;
	let settings: toml::Table = toml::from_str(source)
		.map_err(|_| anyhow::anyhow!("invalid TOML in role configuration"))?;
	ensure!(
		settings.contains_key("roles"),
		"no [roles] table; configure [roles].default or use a direct command (eddington --help)"
	);
	settings.try_into().map_err(|_| {
		anyhow::anyhow!(
			"invalid role or database profile: check components, bind addresses and profile fields"
		)
	})
}

fn arguments(path: &Path, component: &str, bind: Option<SocketAddr>) -> Vec<OsString> {
	let mut args = vec![
		format!("eddington {component}").into(),
		"--config".into(),
		path.as_os_str().to_owned(),
	];
	if let Some(address) = bind {
		args.push(format!("--bind={address}").into());
	}
	args
}

struct Stack {
	api: Option<edd_ingest_api::Settings>,
	ui: Option<edd_ui::Settings>,
}

impl Role {
	fn prepare(
		&self,
		path: &Path,
		databases: &BTreeMap<String, ConnectionProfile>,
	) -> Result<Stack> {
		ensure!(
			!self.components.is_empty(),
			"a role must select at least one component"
		);
		let (mut api, mut ui) = (false, false);
		for component in &self.components {
			let selected = match component.as_str() {
				"ingest-api" => &mut api,
				"ui" => &mut ui,
				_ => bail!("unknown role component; choose ingest-api or ui"),
			};
			ensure!(!*selected, "duplicate component in role");
			*selected = true;
		}
		ensure!(
			api || (self.api_bind.is_none() && self.galaxy_profile.is_none()),
			"api_bind and galaxy_profile require ingest-api"
		);
		ensure!(ui || self.ui_bind.is_none(), "ui_bind requires ui");
		let api = if api {
			let mut args = arguments(path, "ingest-api", self.api_bind);
			if let Some(name) = &self.galaxy_profile {
				let db = databases
					.get(name)
					.context("galaxy_profile must name an existing [databases.NAME]")?;
				ensure!(
					!db.database.is_empty() && !db.user.is_empty(),
					"a galaxy profile needs database and user"
				);
				args.push(format!("--galaxy-database={}", db.database).into());
				args.push(format!("--galaxy-user={}", db.user).into());
				if let Some(host) = &db.host {
					args.push(format!("--galaxy-database-host={host}").into());
				}
				if let Some(port) = db.port {
					args.push(format!("--galaxy-database-port={port}").into());
				}
			}
			Some(edd_ingest_api::Settings::parse_from(args).map_err(|_|anyhow::anyhow!("invalid [edd-ingest-api]: check bind, data_dir, collector_id, token_file, reader_token_file and paired database options"))?)
		} else {
			None
		};
		let ui = if ui {
			let settings = edd_ui::Settings::parse_from(arguments(path, "ui", self.ui_bind))
				.map_err(|_| {
					anyhow::anyhow!("invalid [edd-ui]: check bind, upstream and database settings")
				})?;
			ensure!(
				settings.has_upstream(),
				"ui role requires [edd-ui].upstream or [reader].server"
			);
			Some(settings)
		} else {
			None
		};
		if let (Some(api), Some(ui)) = (&api, &ui) {
			let (a, b) = (api.bind(), ui.bind());
			ensure!(
				a.port() != b.port()
					|| (a.ip() != b.ip() && !a.ip().is_unspecified() && !b.ip().is_unspecified()),
				"duplicate listener bindings for ingest-api and ui"
			);
		}
		Ok(Stack { api, ui })
	}
}

async fn component<T>(settings: Option<T>, run: impl AsyncFnOnce(T) -> Result<()>) -> Result<()> {
	match settings {
		Some(settings) => run(settings).await,
		None => std::future::pending().await,
	}
}

impl Stack {
	async fn serve(self) -> Result<()> {
		let mut signals = edd_eddn::ShutdownSignals::new()?;
		let (stop, rx) = watch::channel(false);
		let (has_api, has_ui) = (self.api.is_some(), self.ui.is_some());
		let api = component(self.api, async |s| {
			if *rx.borrow() {
				return Ok(());
			}
			s.run(rx.clone()).await.context("ingest-api stopped")
		});
		let ui = component(self.ui, async |s| {
			if *rx.borrow() {
				return Ok(());
			}
			s.run(rx.clone()).await.context("ui stopped")
		});
		tokio::pin!(api, ui);
		// Keep ownership of both futures. Signal the sibling and wait for cleanup
		// even if the first service returned an error while starting.
		let (first, api_done, ui_done) = tokio::select! {
			r=&mut api=>(r,true,false),
			r=&mut ui=>(r,false,true),
			r=signals.recv()=>(r.context("shutdown signal failed"),false,false),
		};
		stop.send_replace(true);
		let api_result = if has_api && !api_done {
			api.await
		} else {
			Ok(())
		};
		let ui_result = if has_ui && !ui_done { ui.await } else { Ok(()) };
		first.and(api_result).and(ui_result)
	}
}

pub async fn execute(input: Vec<OsString>) -> Result<()> {
	let options = Options::parse_from(input);
	let path = match options
		.config
		.or_else(|| edd_config::environment("EDDINGTON_CONFIG").map(PathBuf::from))
	{
		Some(path) => path,
		None => edd_config::discover_shared(Path::new("."))?.context(
			"no eddington.toml; set --config PATH or use a direct command (eddington --help)",
		)?,
	};
	let config = load(&path)?;
	let roles = config.roles;
	let name = match options.action {
		Some(Action::Roles { .. }) => {
			for name in roles.named.keys() {
				let marker = if roles.default.as_ref() == Some(name) {
					" (default)"
				} else {
					""
				};
				println!("{name}{marker}");
			}
			return Ok(());
		}
		Some(Action::Run { role }) => role,
		None => roles.default.context(
			"no default role; set [roles].default or use eddington run <ROLE> (see eddington roles list)",
		)?,
	};
	let role = roles
		.named
		.get(&name)
		.context("unknown role; use eddington roles list")?;
	role.prepare(&path, &config.databases)?.serve().await
}
