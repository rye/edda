use crate::{
	App, Credentials, Store, StoreAuthority, config, eddn_capture, http_boundary, router,
	sql_backend, store_reads,
};
use anyhow::{Result, bail};
use edda_domain::CommanderId;
use edda_events::Hub;
use std::{
	sync::{Arc, Mutex},
	time::Duration,
};
use tokio::{sync::watch, task::JoinHandle};
/// # Errors
/// Returns an error if configuration, credentials, storage, or HTTP serving fail.
pub async fn run() -> Result<()> {
	let (args, eddn) = edda_config::parse_or_exit(config::parse_from(std::env::args_os()))?;
	let capture = eddn.map(eddn_capture::Capture::new).transpose()?;
	if args.speak_exploration {
		bail!(
			"Speech moved to edda-events-client. Start edda-ingest-api without --speak-exploration, then run edda-events-client --help for subscriptions and delivery actions."
		);
	}
	let credentials = Credentials::load(&args)?;
	let galaxy_pool = crate::galaxy::reader_pool(crate::galaxy::PoolConfig {
		database: args.galaxy_database.as_deref(),
		user: args.galaxy_user.as_deref(),
		host: args.galaxy_database_host.as_deref(),
		port: args.galaxy_database_port,
		allow_privileged_login: args.galaxy_allow_privileged_login,
		ledger: args.galaxy_market_ledger,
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
				.unwrap_or(edda_commander::PARSER_VERSION),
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
		.merge(crate::companion::router(companion_root, app)?);
	let (capture_shutdown, _) = watch::channel(0);
	let signal_task = watch_shutdown(shutdown_sender, capture_shutdown.clone())?;
	let result = eddn_capture::serve_with_capture(capture, capture_shutdown, async move {
		let result = http_boundary::serve(listener, routes, network_shutdown, tls).await;
		transport_shutdown.send_replace(true);
		result
	})
	.await;
	signal_task.abort();
	result
}

fn watch_shutdown(
	transport: watch::Sender<bool>,
	capture: watch::Sender<u64>,
) -> Result<JoinHandle<()>> {
	let mut signals = edda_eddn::ShutdownSignals::new()?;
	Ok(tokio::spawn(async move {
		loop {
			if let Err(error) = signals.recv().await {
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
) -> Result<Option<edda_http::TlsConfig>> {
	match (cert, key) {
		(Some(cert), Some(key)) => Ok(Some(edda_http::TlsConfig::load(
			cert,
			key,
			Duration::from_secs(3),
		)?)),
		(None, None) => Ok(None),
		_ => bail!("both TLS certificate and private key files are required"),
	}
}

fn bind_listener(address: std::net::SocketAddr, https: bool) -> Result<tokio::net::TcpListener> {
	let listener = edda_http::bind(
		address,
		edda_http::BindOptions {
			backlog: 16,
			reuse_address_on_unix: true,
		},
	)?;
	eprintln!(
		"Edda journal prototype listening on {} ({})",
		listener.local_addr()?,
		if https {
			"HTTPS"
		} else {
			"HTTP; use TLS for protected transport"
		}
	);
	Ok(listener)
}
