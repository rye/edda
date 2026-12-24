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
use tokio::sync::{oneshot, watch};
mod tunnel;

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
	cloud_events: Option<tunnel::Config>,
	full_mcp: Option<tunnel::Config>,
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
	tunnels: Vec<tunnel::Tunnel>,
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
		let (mut api, mut ui, mut cloud, mut full) = (false, false, false, false);
		for component in &self.components {
			let selected = match component.as_str() {
				"ingest-api" => &mut api,
				"ui" => &mut ui,
				"cloud-events" => &mut cloud,
				"full-mcp" => &mut full,
				_ => {
					bail!("unknown role component; choose ingest-api, ui, cloud-events or full-mcp")
				}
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
		ensure!(
			cloud == self.cloud_events.is_some(),
			"select cloud-events and supply its [roles.NAME.cloud_events] settings together"
		);
		ensure!(
			full == self.full_mcp.is_some(),
			"select full-mcp and supply its [roles.NAME.full_mcp] settings together"
		);
		if let (Some(events), Some(mcp)) = (&self.cloud_events, &self.full_mcp) {
			ensure!(
				events.tunnel_id != mcp.tunnel_id,
				"cloud-events and full-mcp need separate tunnel IDs"
			);
		}
		let mut tunnels = Vec::new();
		for (kind, config) in [
			(tunnel::Kind::Events, &self.cloud_events),
			(tunnel::Kind::Mcp, &self.full_mcp),
		] {
			if let Some(config) = config {
				let name = kind.name();
				ensure!(ui.is_some(), "{name} requires ui and ingest-api");
				let api = api
					.as_ref()
					.with_context(|| format!("{name} requires ingest-api"))?;
				tunnels.push(config.prepare(kind, path, api)?);
			}
		}
		Ok(Stack { api, ui, tunnels })
	}
}

// Keep driving every sibling until it has released its resources. A component
// exit requests graceful cleanup but never counts as another user interrupt.
#[derive(Clone)]
struct Shutdown {
	count: watch::Sender<u64>,
	stopping: watch::Sender<bool>,
}

impl Shutdown {
	fn new() -> Self {
		Self {
			count: watch::channel(0).0,
			stopping: watch::channel(false).0,
		}
	}

	fn request(&self, interrupt: bool) {
		self.count.send_modify(|n| {
			*n = if interrupt {
				n.saturating_add(1)
			} else {
				(*n).max(1)
			}
		});
		self.stopping.send_replace(true);
	}

	async fn component<T>(
		&self,
		settings: Option<T>,
		run: impl AsyncFnOnce(T) -> Result<()>,
	) -> Result<()> {
		if let Some(settings) = settings
			&& !*self.stopping.borrow()
		{
			let result = run(settings).await;
			self.request(false);
			result?;
		}
		Ok(())
	}

	async fn drive(
		&self,
		services: impl Future<Output = Result<()>>,
		mut signal: impl AsyncFnMut() -> std::io::Result<()>,
	) -> Result<()> {
		tokio::pin!(services);
		loop {
			tokio::select! {
				done = &mut services => return done,
				result = signal() => {
					self.request(true);
					if let Err(error) = result {
						services.await?;
						return Err(error).context("shutdown signal failed");
					}
				}
			}
		}
	}
}

pub async fn run_api(api: edd_ingest_api::Settings) -> Result<()> {
	Stack {
		api: Some(api),
		ui: None,
		tunnels: Vec::new(),
	}
	.serve()
	.await
}

impl Stack {
	async fn serve(self) -> Result<()> {
		let mut signals = edd_eddn::ShutdownSignals::new()?;
		let stop = Shutdown::new();
		let (api_ready, api_started) = oneshot::channel();
		let (ui_ready, ui_started) = oneshot::channel();
		let wait_api = self.api.is_some();
		let api = Box::pin(stop.component(self.api, async |s| {
			s.run(stop.count.subscribe(), api_ready)
				.await
				.context("ingest-api stopped")
		}));
		let ui = Box::pin(stop.component(self.ui, async |s| {
			if wait_api && (api_started.await.is_err() || *stop.stopping.borrow()) {
				return Ok(());
			}
			if wait_api {
				eprintln!("ingest-api listening; collector activity unconfirmed");
			}
			s.run(stop.stopping.subscribe(), Some(ui_ready))
				.await
				.context("ui stopped")
		}));
		let tunnels = (!self.tunnels.is_empty()).then_some(self.tunnels);
		let tunnels = Box::pin(stop.component(tunnels, async |tunnels| {
			if ui_started.await.is_err() || *stop.stopping.borrow() {
				return Ok(());
			}
			eprintln!("ui ready; starting tunnels");
			// One failed tunnel stops the role, which lets the other drain.
			let run = async |tunnel: Option<tunnel::Tunnel>| {
				let Some(tunnel) = tunnel else {
					return Ok(());
				};
				let result = tunnel.run(stop.stopping.subscribe()).await;
				if result.is_err() {
					stop.request(false);
				}
				result
			};
			let mut tunnels = tunnels.into_iter();
			let (first, second) = tokio::join!(run(tunnels.next()), run(tunnels.next()));
			first.and(second)
		}));
		stop.drive(
			async {
				let (api, ui, tunnels) = tokio::join!(api, ui, tunnels);
				api.and(ui).and(tunnels)
			},
			async || signals.recv().await,
		)
		.await
	}
}

#[cfg(test)]
#[tokio::test]
async fn ui_drains_while_api_waits_for_second_signal() {
	let stop = Shutdown::new();
	let mut count = stop.count.subscribe();
	let mut stopping = stop.stopping.subscribe();
	let (sent, mut received) = tokio::sync::mpsc::channel(2);
	let api = stop.component(Some(()), async |()| {
		count.wait_for(|n| *n == 2).await?;
		Ok(())
	});
	let ui = stop.component(Some(()), async |()| {
		stopping.wait_for(|value| *value).await?;
		assert_eq!(*stop.count.borrow(), 1);
		sent.send(()).await?;
		Ok(())
	});
	let services = async {
		let (api, ui) = tokio::join!(api, ui);
		api.and(ui)
	};
	let run = stop.drive(services, async || {
		received.recv().await.unwrap();
		Ok(())
	});
	let check = async {
		tokio::task::yield_now().await;
		sent.send(()).await.unwrap();
	};
	tokio::time::timeout(std::time::Duration::from_secs(2), async {
		tokio::join!(run, check).0.unwrap();
	})
	.await
	.unwrap();
	assert_eq!(*stop.count.borrow(), 2);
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
