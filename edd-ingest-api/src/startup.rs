use crate::{
	App, Credentials, Store, StoreAuthority,
	commanders::{self, Commanders, Entry},
	config::{self, CommanderSettings},
	dashboard::{self, Dashboard},
	database::{GalaxyConfig, GalaxyReader},
	deep_searches::{self, DeepSearches},
	eddn_capture, footfall, http_boundary,
	pairing::Pairing,
	public_search::{self, PublicSearch},
	routes,
	search_metrics::{self, Comparisons, SearchMetrics},
	sql_backend, store_reads,
};
use anyhow::{Context, Result, bail};
use edd_domain::CommanderId;
use edd_events::Hub;
use std::{
	sync::{Arc, Mutex},
	time::Duration,
};
use tokio::{sync::watch, task::JoinHandle};
/// The settings of the server, read and checked, before it is started.
///
/// The [crate documentation](crate#settings) describes the settings. They can contain
/// private values, so the [`Debug`](std::fmt::Debug) output shows none of them.
pub struct Settings(config::Args, config::Services);

impl std::fmt::Debug for Settings {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Settings").finish_non_exhaustive()
	}
}

impl Settings {
	/// Reads the settings from the command line and the configuration file.
	///
	/// `input` begins with the name of the program, as [`std::env::args_os`] does. The
	/// function reads neither the token files nor any stored data.
	///
	/// # Errors
	///
	/// Returns an error if the configuration file cannot be read, or if a setting is
	/// missing, unknown or invalid. For `--help` and for a wrong command line, the error
	/// contains a [`clap::Error`], which can print itself. Some settings are only checked by
	/// [`run`](Self::run).
	pub fn parse_from(input: Vec<std::ffi::OsString>) -> Result<Self> {
		config::parse_from(input).map(|(args, services)| Self(args, services))
	}

	/// The address on which the server will listen, from the setting `bind`.
	///
	/// The default is `127.0.0.1:8733`. Port 0 lets the operating system choose a free port, and
	/// is still 0 here.
	#[must_use]
	pub fn bind(&self) -> std::net::SocketAddr {
		self.0.bind
	}

	/// Tells a program on the same computer how to follow the events of the commander: the
	/// address of the server, and the file with the token of the readers.
	///
	/// This is for `eddington run`, if it also starts a *tunnel*: a program through which an
	/// outside service reaches Eddington's MCP server. If the server listens on all
	/// addresses of the computer, the result has the loopback address, such as `127.0.0.1`.
	/// The server does not have to run yet, and the file is not opened.
	///
	/// # Errors
	///
	/// Returns an error if the server
	///
	/// - listens on only one address and this is not a loopback address,
	/// - uses port 0 or HTTPS,
	/// - uses one token for collectors and readers, which only an option for development
	///   allows.
	pub fn local_event_feed(&self) -> Result<(std::net::SocketAddr, &std::path::Path)> {
		let mut address = self.bind();
		if address.ip().is_unspecified() {
			address.set_ip(if address.is_ipv4() {
				std::net::Ipv4Addr::LOCALHOST.into()
			} else {
				std::net::Ipv6Addr::LOCALHOST.into()
			});
		}
		if !address.ip().is_loopback() || address.port() == 0 || self.0.tls_cert_file.is_some() {
			bail!("tunnel needs local HTTP on a fixed loopback or wildcard API port");
		}
		if self.0.allow_shared_credentials_for_development {
			bail!("tunnel requires a separate private reader credential");
		}
		let Some(reader) = &self.0.reader_token_file else {
			bail!("tunnel requires reader_token_file");
		};
		Ok((address, reader))
	}

	/// Checks the two secrets of a tunnel, before it is started.
	///
	/// `reader` is the file with which the tunnel reads from this server. `runtime` is the
	/// file with the tunnel's key for its own service. That key must not be one of this
	/// server's tokens, since it leaves the computer.
	///
	/// It reads both files and the token files of the settings. The server does not have to
	/// run.
	///
	/// # Errors
	///
	/// Returns an error if
	///
	/// - a file cannot be read or does not contain a valid token,
	/// - `reader` is not the token of the readers, but for example that of the collector,
	/// - `runtime` contains the token of a reader, a collector or the cache controller from
	///   the settings.
	pub fn check_event_credentials(
		&self,
		reader: &std::path::Path,
		runtime: &std::path::Path,
	) -> Result<()> {
		fn bearer(path: &std::path::Path) -> Result<axum::http::HeaderMap> {
			use std::io::Read;
			let mut token = String::new();
			std::fs::File::open(path)?
				.take(4098)
				.read_to_string(&mut token)?;
			if token.trim().is_empty() || token.trim().len() > 4096 {
				bail!("invalid credential file");
			}
			let mut headers = axum::http::HeaderMap::new();
			headers.insert("authorization", format!("Bearer {}", token.trim()).parse()?);
			Ok(headers)
		}
		let credentials = Credentials::load(&self.0)?;
		if !credentials.reader.authorizes(&bearer(reader)?) {
			bail!(
				"tunnel reader rejected: select the private reader credential, never the collector credential"
			);
		}
		let key = bearer(runtime)?;
		let mut all = vec![credentials];
		for settings in self.1.commanders.values() {
			all.push(all[0].for_commander(settings)?);
		}
		for credentials in all {
			if credentials.reader.authorizes(&key)
				|| credentials.collector.authorizes(&key)
				|| credentials.interest.is_some_and(|c| c.authorizes(&key))
			{
				bail!("tunnel runtime key must be independent of API credentials");
			}
		}
		Ok(())
	}

	/// Runs the server until it is told to stop.
	///
	/// It opens the stored data first, which can take a while for a long journal. Then it
	/// opens the port and sends a message to `ready`. If the start fails, `ready` is dropped
	/// without a message.
	///
	/// `stop` counts how often the user asked the program to stop, beginning at 0. With any
	/// other number, the server accepts no new requests, gives those that run about 5
	/// seconds, and ends the services that it has embedded. With 2 or more, the recording of
	/// the EDDN feed stops without finishing its work.
	///
	/// # Errors
	///
	/// Returns an error, for example, if
	///
	/// - a setting is invalid or does not fit the others,
	/// - a token file cannot be read, or two tokens that must differ are equal,
	/// - no commander can be opened. If only some fail, the server starts without them and
	///   prints why,
	/// - the port is in use or not allowed,
	/// - the accounts or a database that the settings require cannot be opened.
	pub async fn run(
		self,
		stop: watch::Receiver<u64>,
		ready: tokio::sync::oneshot::Sender<()>,
	) -> Result<()> {
		let Self(args, services) = self;
		let capture = services.eddn.map(eddn_capture::Capture::new).transpose()?;
		let maintenance = services.maintenance.map(maintenance_config).transpose()?;
		if args.speak_exploration {
			bail!(
				"the API no longer speaks. Remove speak_exploration, and use eddington events to hear what happens: eddington events --help shows how"
			);
		}
		if let Some(public) = &services.public_search {
			public.validate(services.accounts.is_some(), galaxy_config(&args))?;
		}
		let credentials = Credentials::load(&args)?;
		let added_root = services.accounts.as_ref();
		let added_root = added_root.and_then(|accounts| accounts.commanders_dir.clone());
		let accounts = open_accounts(services.accounts, args.dashboard_trusted_devices).await?;
		let galaxy_db = GalaxyReader::new(galaxy_config(&args))?;
		let tls = tls_config(args.tls_cert_file.as_deref(), args.tls_key_file.as_deref())?;
		let settings = config::commanders(&args, services.commanders)?;
		let added_root = config::added_commanders(added_root, &settings);
		let deep_searches = DeepSetup::new(
			services.deep_searches,
			&args,
			accounts.as_ref(),
			galaxy_db.as_ref(),
			archive_paths(&settings, added_root.as_deref().ok()),
		)?;
		let (shutdown_sender, shutdown) = watch::channel(false);
		let search_metrics = search_metrics(
			&args,
			services.search_comparisons.as_ref(),
			galaxy_db.as_ref(),
			deep_searches.as_ref().map(|deep| &deep.reader),
			&shutdown,
		)?;

		let network_shutdown = shutdown.clone();
		let shutdown_services = shutdown_sender.clone();
		credentials.print_sharing();
		if let Some(galaxy) = &galaxy_db {
			tokio::spawn(galaxy.clone().keep_marks(shutdown.clone()));
		}
		let public_search = services.public_search.map(|public| {
			PublicSearch::start(
				public,
				galaxy_db.as_ref(),
				&search_metrics,
				shutdown.clone(),
			)
		});
		let opening = Opening {
			credentials,
			freshness: args
				.private_source_max_age_seconds
				.map(crate::freshness::SourceAgePolicy::new),
			galaxy: galaxy_db.clone(),
			shutdown,
		};
		let commanders = opening.open(settings).await?;
		let deep_searches = deep_searches
			.map(|deep| deep.start(&commanders, &network_shutdown))
			.transpose()?;
		let parser = args.journal_parser_version;
		let pairing = open_pairing(accounts.as_ref(), &commanders, opening, added_root, parser);
		let pairing = pairing.await?;
		let listener = bind_listener(args.bind, tls.is_some())?;
		let routes = all_routes(
			&commanders,
			args.dashboard_sync_dir
				.or_else(|| capture.as_ref().map(|capture| capture.root().to_owned())),
			galaxy_db,
			pairing,
			&dashboard::Options {
				trusted_devices: args.dashboard_trusted_devices,
				accounts: accounts.clone(),
				database: args.dashboard_database,
				database_host: args.dashboard_database_host,
				database_port: args.dashboard_database_port,
				maintenance_user: args.dashboard_maintenance_user,
				capture_status: capture.as_ref().map(eddn_capture::Capture::status),
				search_metrics,
				public_search,
				deep_searches,
			},
		)?;
		let routes = with_accounts(routes, accounts, &network_shutdown);
		let (capture_shutdown, _) = watch::channel(0);
		let signal_task = watch_shutdown(shutdown_sender.clone(), capture_shutdown.clone(), stop);
		let serve = eddn_capture::serve_with_capture(capture, capture_shutdown, async move {
			let _ = ready.send(());
			let result = http_boundary::serve(listener, routes, network_shutdown, tls).await;
			shutdown_sender.send_replace(true);
			result
		});
		let result = serve_with_maintenance(maintenance, shutdown_services, serve).await;
		signal_task.abort();
		result
	}
}

fn galaxy_config(args: &config::Args) -> GalaxyConfig<'_> {
	GalaxyConfig {
		database: args.galaxy_database.as_deref(),
		user: args.galaxy_user.as_deref(),
		host: args.galaxy_database_host.as_deref(),
		port: args.galaxy_database_port,
		allow_privileged_login: args.galaxy_allow_privileged_login,
	}
}

/// What the searches in the background need, checked before anything is opened.
struct DeepSetup {
	settings: deep_searches::Settings,
	limits: deep_searches::Limits,
	accounts: edd_accounts::Accounts,
	foreground: GalaxyReader,
	reader: GalaxyReader,
}

/// Include the root for future pairings as well as the configured commanders.
fn archive_paths<'a>(
	settings: &'a [(CommanderId, CommanderSettings)],
	added: Option<&'a std::path::Path>,
) -> impl Iterator<Item = &'a std::path::Path> {
	settings
		.iter()
		.map(|(_, one)| one.data_dir.as_path())
		.chain(added)
}

impl DeepSetup {
	/// None if there are none.
	fn new<'a>(
		settings: Option<deep_searches::Settings>,
		args: &config::Args,
		accounts: Option<&edd_accounts::Accounts>,
		galaxy: Option<&GalaxyReader>,
		data: impl IntoIterator<Item = &'a std::path::Path>,
	) -> Result<Option<Self>> {
		let Some(settings) = settings else {
			return Ok(None);
		};
		let accounts = accounts.context(
			"[edd-ingest-api.deep_searches] needs [edd-ingest-api.accounts], which say who asks",
		)?;
		Ok(Some(Self {
			limits: settings.validate(data)?,
			settings,
			accounts: accounts.clone(),
			reader: GalaxyReader::for_deep_searches(galaxy_config(args))?,
			foreground: galaxy
				.context("deep searches need a galaxy database")?
				.clone(),
		}))
	}

	fn start(
		self,
		commanders: &Commanders,
		shutdown: &watch::Receiver<bool>,
	) -> Result<DeepSearches> {
		let sources = deep_searches::Sources {
			accounts: self.accounts,
			commanders: commanders.clone(),
			foreground: self.foreground,
			reader: self.reader,
		};
		DeepSearches::start(&self.settings, self.limits, sources, shutdown.clone())
	}
}

/// Counts searches unless that is turned off, and compares some only if asked to.
pub(crate) fn search_metrics(
	args: &config::Args,
	comparisons: Option<&search_metrics::Settings>,
	galaxy: Option<&GalaxyReader>,
	deep_searches: Option<&GalaxyReader>,
	shutdown: &watch::Receiver<bool>,
) -> Result<SearchMetrics> {
	let Some(settings) = comparisons else {
		return Ok(SearchMetrics::unless(args.disable_galaxy_search_metrics));
	};
	if args.disable_galaxy_search_metrics {
		bail!(
			"[edd-ingest-api.search_comparisons] needs the search metrics: remove disable_galaxy_search_metrics"
		);
	}
	let limits = settings.limits()?;
	let reader = GalaxyReader::for_comparisons(galaxy_config(args))?;
	let foreground = galaxy.context("search comparisons need a galaxy database")?;
	let metrics = SearchMetrics::new();
	let comparisons = Comparisons::start(
		limits,
		std::iter::once(foreground)
			.chain(deep_searches)
			.cloned()
			.collect(),
		reader,
		metrics.clone(),
		shutdown.clone(),
	);
	Ok(metrics.with_comparisons(comparisons))
}

/// The whole API, except for accounts.
pub(crate) fn all_routes(
	commanders: &Commanders,
	sync_dir: Option<std::path::PathBuf>,
	galaxy: Option<GalaxyReader>,
	pairing: Option<Pairing>,
	options: &dashboard::Options,
) -> Result<axum::Router> {
	let dashboard = Dashboard::new(commanders, options)?;
	Ok(routes::shared_router(commanders.clone())
		.merge(eddn_capture::health(options.capture_status.clone()))
		.merge(crate::galaxy::api_router(
			commanders,
			galaxy.clone(),
			options.search_metrics.clone(),
		))
		.merge(public_search::router(options.public_search.clone()))
		.merge(dashboard.shared_router(sync_dir, galaxy, options)?)
		.merge(commanders::routes(commanders, &dashboard, pairing)))
}

/// What every commander is opened with.
pub(crate) struct Opening {
	/// Of the first commander. The others have the same readers.
	pub(crate) credentials: Credentials,
	pub(crate) freshness: Option<crate::freshness::SourceAgePolicy>,
	pub(crate) galaxy: Option<GalaxyReader>,
	pub(crate) shutdown: watch::Receiver<bool>,
}

impl Opening {
	/// Opens each commander. One that fails doesn't stop the others.
	pub(crate) async fn open(
		&self,
		settings: Vec<(CommanderId, CommanderSettings)>,
	) -> Result<Commanders> {
		let mut entries = Vec::new();
		let mut failure = None;
		for (index, (id, settings)) in settings.into_iter().enumerate() {
			let credentials = if index == 0 {
				self.credentials.clone()
			} else {
				self.credentials
					.for_commander(&settings)
					.with_context(|| format!("commander {}", id.as_str()))?
			};
			let (entry, error) = self.entry(id, settings, credentials).await?;
			if let Some(error) = &error {
				eprintln!(
					"error: commander {} is unavailable until you restart the API: {}",
					entry.id.as_str(),
					edd_pg_session::safe_cause(error)
				);
			}
			failure = failure.or(error);
			entries.push(entry);
		}
		Credentials::check_independent(entries.iter().map(|entry| &entry.credentials))?;
		if entries.iter().all(|entry| entry.app.is_none())
			&& let Some(failure) = failure
		{
			return Err(failure);
		}
		Ok(Commanders::new(self.credentials.reader, entries))
	}

	/// The commander, and why its data could not be opened.
	pub(crate) async fn entry(
		&self,
		id: CommanderId,
		settings: CommanderSettings,
		mut credentials: Credentials,
	) -> Result<(Entry, Option<anyhow::Error>)> {
		let paired = credentials.accept_paired()?;
		let (app, companion, failure) = match self.open_one(&id, &settings, &credentials).await {
			Ok((app, companion)) => (Some(app), Some(companion), None),
			Err(error) => (None, None, Some(error)),
		};
		let entry = Entry {
			name: settings.name.unwrap_or_else(|| id.as_str().to_owned()),
			id,
			credentials,
			collector: settings.collector_id,
			paired: Some(paired),
			app,
			companion,
			voice: footfall::Sources::new(self.galaxy.clone()),
		};
		Ok((entry, failure))
	}

	async fn open_one(
		&self,
		id: &CommanderId,
		settings: &CommanderSettings,
		credentials: &Credentials,
	) -> Result<(App, crate::companion::Companion)> {
		let (store, hub) = open_store(id, settings, self.shutdown.clone()).await?;
		let app = App {
			store,
			read_slots: store_reads::slots(),
			freshness: self.freshness,
			credentials: credentials.clone(),
			commander_id: id.clone(),
			collector_id: settings.collector_id.as_str().into(),
			hub,
			shutdown: self.shutdown.clone(),
		};
		let files = settings.data_dir.join("companion");
		let companion = crate::companion::routes(files, &app, self.galaxy.clone())?;
		Ok((app, companion))
	}
}

async fn open_store(
	commander_id: &CommanderId,
	settings: &CommanderSettings,
	shutdown: watch::Receiver<bool>,
) -> Result<(StoreAuthority, Hub)> {
	if let Some(config) = &settings.commander_sql_config {
		let (backend, hub) = sql_backend::Backend::start(
			config,
			settings.data_dir.clone(),
			commander_id.clone(),
			&settings.collector_id,
			shutdown,
		)
		.await?;
		return Ok((StoreAuthority::Sql(backend), hub));
	}
	let mut store = Store::open_with_parser(
		settings.data_dir.clone(),
		settings.collector_id.clone(),
		settings
			.journal_parser_version
			.unwrap_or(edd_commander_state::LEGACY_PARSER_VERSION),
	)?;
	let hub = Hub::new(store.highest_stored_sequence());
	store.attach_hub(hub.clone());
	Ok((StoreAuthority::Legacy(Arc::new(Mutex::new(store))), hub))
}

/// Also opens the commanders that paired collectors have added.
async fn open_pairing(
	accounts: Option<&edd_accounts::Accounts>,
	commanders: &Commanders,
	opening: Opening,
	root: Result<std::path::PathBuf>,
	parser: Option<u32>,
) -> Result<Option<Pairing>> {
	let Some(accounts) = accounts else {
		return Ok(None);
	};
	let pairing = Pairing::new(accounts.clone(), commanders.clone(), opening, root?, parser);
	pairing.open().await?;
	Ok(Some(pairing))
}

async fn open_accounts(
	config: Option<edd_accounts::Config>,
	trusted_devices: bool,
) -> Result<Option<edd_accounts::Accounts>> {
	let Some(config) = config else {
		return Ok(None);
	};
	if trusted_devices {
		bail!(
			"dashboard_trusted_devices lets everyone in without an account: remove it, or [edd-ingest-api.accounts]"
		);
	}
	edd_accounts::Accounts::open(&config).await.map(Some)
}

fn with_accounts(
	routes: axum::Router,
	accounts: Option<edd_accounts::Accounts>,
	shutdown: &watch::Receiver<bool>,
) -> axum::Router {
	let Some(accounts) = accounts else {
		return routes;
	};
	let routes = routes.merge(accounts.routes());
	tokio::spawn(accounts.watch(shutdown.clone()));
	routes
}

/// How long after a failure the maintenance starts again.
const MAINTENANCE_RETRY: Duration = Duration::from_secs(30);

type Maintenance = (edd_galaxy_sync::maintenance::Settings, String);

/// Reject invalid settings before serving instead of retrying them forever.
fn maintenance_config(settings: edd_galaxy_sync::maintenance::Settings) -> Result<Maintenance> {
	settings.validate()?;
	let database_url = std::env::var("DATABASE_URL").map_err(|_withheld| {
		anyhow::anyhow!("[edd-ingest-api.maintenance] requires the writer DATABASE_URL")
	})?;
	Ok((settings, database_url))
}

async fn serve_with_maintenance(
	maintenance: Option<Maintenance>,
	shutdown: watch::Sender<bool>,
	serve: impl Future<Output = Result<()>>,
) -> Result<()> {
	let Some(maintenance) = maintenance else {
		return serve.await;
	};
	let maintenance = tokio::spawn(supervise_maintenance(maintenance, shutdown.subscribe()));
	let result = serve.await;
	shutdown.send_replace(true);
	if let Err(error) = maintenance.await {
		eprintln!("error: Spansh maintenance ended unexpectedly: {error}");
	}
	result
}

async fn supervise_maintenance(
	(settings, database_url): Maintenance,
	mut shutdown: watch::Receiver<bool>,
) {
	use futures_util::FutureExt;
	while !*shutdown.borrow() {
		let mut stopping = shutdown.clone();
		let stop = async move {
			let _ = stopping.wait_for(|stopping| *stopping).await;
			Ok(())
		};
		let config =
			edd_galaxy_sync::maintenance::Config::new(settings.clone(), database_url.clone());
		// Contain a panic to this attempt so the API keeps serving and maintenance retries.
		let result =
			std::panic::AssertUnwindSafe(Box::pin(edd_galaxy_sync::maintenance::run(config, stop)))
				.catch_unwind()
				.await
				.unwrap_or_else(|_| Err(anyhow::anyhow!("Spansh maintenance panicked")));
		match result {
			Ok(()) => return,
			Err(_) if *shutdown.borrow() => return,
			Err(error) => eprintln!(
				"warning: Spansh maintenance failed; trying again in {} seconds: {error:#}",
				MAINTENANCE_RETRY.as_secs()
			),
		}
		tokio::select! {
			_ = shutdown.wait_for(|stopping| *stopping) => return,
			() = tokio::time::sleep(MAINTENANCE_RETRY) => {}
		}
	}
}

fn watch_shutdown(
	transport: watch::Sender<bool>,
	capture: watch::Sender<u64>,
	mut stop: watch::Receiver<u64>,
) -> JoinHandle<()> {
	// The CLI counts interrupts once for both standalone and composed services.
	tokio::spawn(async move {
		while stop.wait_for(|count| *count != 0).await.is_ok() {
			let count = *stop.borrow_and_update();
			capture.send_modify(|current| *current = (*current).max(count));
			transport.send_replace(true);
			if count >= 2 || stop.changed().await.is_err() {
				break;
			}
		}
	})
}

fn tls_config(
	cert: Option<&std::path::Path>,
	key: Option<&std::path::Path>,
) -> Result<Option<edd_http::TlsConfig>> {
	match (cert, key) {
		(Some(cert), Some(key)) => Ok(Some(edd_http::TlsConfig::load(
			cert,
			key,
			Duration::from_secs(3),
		)?)),
		(None, None) => Ok(None),
		_ => bail!("both TLS certificate and private key files are required"),
	}
}

fn bind_listener(address: std::net::SocketAddr, https: bool) -> Result<tokio::net::TcpListener> {
	let listener = edd_http::bind(
		address,
		edd_http::BindOptions {
			backlog: 16,
			reuse_address_on_unix: true,
		},
	)
	.with_context(|| format!("cannot listen on {address}"))?;
	eprintln!(
		"Eddington API listening on {} ({})",
		listener.local_addr()?,
		if https {
			"HTTPS"
		} else {
			"HTTP, which is not encrypted"
		}
	);
	Ok(listener)
}
