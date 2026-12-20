use crate::{
	App, Credentials, Store, StoreAuthority, config, eddn_capture, http_boundary, router,
	sql_backend, store_reads,
};
use anyhow::{Result, bail};
use edd_domain::CommanderId;
use edd_events::Hub;
use std::{
	sync::{Arc, Mutex},
	time::Duration,
};
use tokio::{sync::watch, task::JoinHandle};
/// # Errors
/// Returns an error if configuration, credentials, storage, or HTTP serving fail.
pub async fn run() -> Result<()> {
	let (_owner, shutdown) = watch::channel(false);
	edd_config::parse_or_exit(Settings::parse_from(std::env::args_os().collect()))?
		.run(shutdown)
		.await
}

/// Validated API arguments and optional embedded services, before opening any storage.
pub struct Settings(config::Args, config::Services);

impl Settings {
	/// # Errors
	/// Returns configuration errors or the original Clap help/error.
	pub fn parse_from(input: Vec<std::ffi::OsString>) -> Result<Self> {
		config::parse_from(input).map(|(args, services)| Self(args, services))
	}

	#[must_use]
	pub fn bind(&self) -> std::net::SocketAddr {
		self.0.bind
	}

	/// # Errors
	/// Returns startup or serving failures after shutting down embedded services.
	pub async fn run(self, stop: watch::Receiver<bool>) -> Result<()> {
		let Self(args, services) = self;
		let capture = services.eddn.map(eddn_capture::Capture::new).transpose()?;
		let maintenance = services.maintenance.map(maintenance_config).transpose()?;
		if args.speak_exploration {
			bail!(
				"Speech moved to edd-events-client. Start eddington ingest-api without --speak-exploration, then run eddington events --help for subscriptions and delivery actions."
			);
		}
		let credentials = Credentials::load(&args)?;
		let galaxy_pool = crate::galaxy::reader_pool(crate::galaxy::PoolConfig {
			database: args.galaxy_database.as_deref(),
			user: args.galaxy_user.as_deref(),
			host: args.galaxy_database_host.as_deref(),
			port: args.galaxy_database_port,
			allow_privileged_login: args.galaxy_allow_privileged_login,
		})?;
		let companion_root = args.data_dir.join("companion");
		let tls = tls_config(args.tls_cert_file.as_deref(), args.tls_key_file.as_deref())?;
		let commander_id = CommanderId::new(args.commander_id)?;
		if args.collector_id.is_empty() || args.collector_id.len() > 128 {
			bail!("collector ID must contain 1–128 characters");
		}
		let (shutdown_sender, shutdown) = watch::channel(false);
		let network_shutdown = shutdown.clone();
		let transport_shutdown = shutdown_sender.clone();
		let shutdown_services = shutdown_sender.clone();
		let (store, hub) = if let Some(config) = &args.commander_sql_config {
			let (backend, hub) = sql_backend::Backend::start(
				config,
				args.data_dir,
				commander_id.clone(),
				&args.collector_id,
				shutdown.clone(),
			)
			.await?;
			(StoreAuthority::Sql(backend), hub)
		} else {
			let mut store = Store::open_with_parser(
				args.data_dir,
				args.collector_id.clone(),
				args.journal_parser_version
					.unwrap_or(edd_commander::PARSER_VERSION),
			)?;
			let hub = Hub::new(store.highest_stored_sequence());
			store.attach_hub(hub.clone());
			(StoreAuthority::Legacy(Arc::new(Mutex::new(store))), hub)
		};
		eprintln!(
			"journal_credentials legacy_shared_development={}",
			credentials.legacy_shared
		);
		let app = App {
			store,
			read_slots: store_reads::slots(),
			freshness: args
				.private_source_max_age_seconds
				.map(crate::freshness::SourceAgePolicy::new),
			credentials: credentials.clone(),
			commander_id,
			collector_id: Arc::new(args.collector_id),
			hub,
			shutdown,
		};
		let voice = crate::footfall::Sources::new(galaxy_pool.clone());
		let galaxy = crate::galaxy::router_with_pool(app.clone(), galaxy_pool.clone());
		let listener = bind_listener(args.bind, tls.is_some())?;
		let dashboard = crate::dashboard::router_with_options(
			app.clone(),
			args.dashboard_sync_dir
				.or_else(|| capture.as_ref().map(|capture| capture.root().to_owned())),
			galaxy_pool,
			&crate::dashboard::Options {
				trusted_devices: args.dashboard_trusted_devices,
				database: args.dashboard_database,
				database_host: args.dashboard_database_host,
				database_port: args.dashboard_database_port,
				maintenance_user: args.dashboard_maintenance_user,
				capture_status: capture.as_ref().map(eddn_capture::Capture::status),
			},
		)?;
		let routes = router(app.clone())
			.merge(eddn_capture::health(
				capture.as_ref().map(eddn_capture::Capture::status),
			))
			.merge(dashboard)
			.merge(galaxy)
			.merge(crate::companion::router(companion_root, app)?)
			.layer(axum::Extension(voice));
		let (capture_shutdown, _) = watch::channel(0);
		let signal_task = watch_shutdown(shutdown_sender, capture_shutdown.clone(), stop)?;
		let serve = eddn_capture::serve_with_capture(capture, capture_shutdown, async move {
			let result = http_boundary::serve(listener, routes, network_shutdown, tls).await;
			transport_shutdown.send_replace(true);
			result
		});
		let result = serve_with_maintenance(maintenance, shutdown_services, serve).await;
		signal_task.abort();
		result
	}
}

type Maintenance = (edd_galaxy_sync::maintenance::Settings, String);

/// Reject invalid settings before serving instead of retrying them forever.
fn maintenance_config(settings: edd_galaxy_sync::maintenance::Settings) -> Result<Maintenance> {
	settings.validate()?;
	let database_url = std::env::var("DATABASE_URL").map_err(|_| {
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
		eprintln!("Spansh maintenance supervisor failed: {error}");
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
			Err(error) => eprintln!("Spansh maintenance stopped: {error:#}"),
		}
		tokio::select! {
			_ = shutdown.wait_for(|stopping| *stopping) => return,
			() = tokio::time::sleep(Duration::from_secs(30)) => {}
		}
	}
}

fn watch_shutdown(
	transport: watch::Sender<bool>,
	capture: watch::Sender<u64>,
	mut stop: watch::Receiver<bool>,
) -> Result<JoinHandle<()>> {
	let mut signals = edd_eddn::ShutdownSignals::new()?;
	Ok(tokio::spawn(async move {
		loop {
			let signal = tokio::select! {
				result = signals.recv() => result,
				_ = stop.wait_for(|value| *value) => {
					transport.send_replace(true);
					capture.send_if_modified(|count| {
						if *count != 0 {return false;}
						*count = 1;
						true
					});
					break;
				}
			};
			if let Err(error) = signal {
				eprintln!("shutdown signal listener failed: {error}");
				transport.send_replace(true);
				capture.send_if_modified(|count| {
					if *count != 0 {
						return false;
					}
					*count = 1;
					true
				});
				break;
			}
			// Publish every signal to capture, even after transport has stopped.
			capture.send_modify(|count| *count += 1);
			transport.send_replace(true);
		}
	}))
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
	)?;
	eprintln!(
		"Eddington journal prototype listening on {} ({})",
		listener.local_addr()?,
		if https {
			"HTTPS"
		} else {
			"HTTP; use TLS for protected transport"
		}
	);
	Ok(listener)
}
