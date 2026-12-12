use crate::{
	App, Credentials, Store, StoreAuthority, config::Args, http_boundary, router, sql_backend,
	store_reads,
};
use anyhow::{Result, bail};
use edda_domain::CommanderId;
use edda_events::Hub;
use std::{
	sync::{Arc, Mutex},
	time::Duration,
};
pub async fn run() -> Result<()> {
	let args: Args = edda_config::parse("edda-ingest-api")?;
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
	let companion_collector = args.collector_id.clone();
	let tls = match (&args.tls_cert_file, &args.tls_key_file) {
		(Some(cert), Some(key)) => Some(edda_http::TlsConfig::load(
			cert,
			key,
			Duration::from_secs(3),
		)?),
		(None, None) => None,
		_ => bail!("both TLS certificate and private key files are required"),
	};
	let commander_id = CommanderId::new(args.commander_id)?;
	if args.collector_id.is_empty() || args.collector_id.len() > 128 {
		bail!("collector ID must contain 1–128 characters");
	}
	let (shutdown_sender, shutdown) = tokio::sync::watch::channel(false);
	let network_shutdown = shutdown.clone();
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
	let listener = edda_http::bind(
		args.bind,
		edda_http::BindOptions {
			backlog: 16,
			reuse_address_on_unix: true,
		},
	)?;
	eprintln!(
		"Edda journal prototype listening on {} ({})",
		listener.local_addr()?,
		if tls.is_some() {
			"HTTPS"
		} else {
			"HTTP; use TLS for protected transport"
		}
	);
	tokio::spawn(async move {
		let _ = tokio::signal::ctrl_c().await;
		// Close active SSE bodies instead of waiting forever for live streams.
		shutdown_sender.send_replace(true);
	});
	let dashboard = crate::dashboard::router_with_options(
		app.clone(),
		args.dashboard_sync_dir,
		galaxy_pool,
		crate::dashboard::Options {
			trusted_devices: args.dashboard_trusted_devices,
			database: args.dashboard_database,
			database_host: args.dashboard_database_host,
			database_port: args.dashboard_database_port,
			maintenance_user: args.dashboard_maintenance_user,
		},
	)?;
	let routes = router(app)
		.merge(dashboard)
		.merge(galaxy)
		.merge(crate::companion::router(
			companion_root,
			credentials,
			companion_collector,
		)?);
	http_boundary::serve(listener, routes, network_shutdown, tls).await?;
	Ok(())
}
