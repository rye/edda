use crate::{Bridge, catalog, config::Args, http, hydration};
use anyhow::{Context, Result, ensure};
use rmcp::{ServiceExt, transport::stdio};
use std::{fs::File, io::Read, sync::Arc, time::Duration};
use tokio::sync::Semaphore;
pub async fn run() -> Result<()> {
	let mut argv = std::env::args_os().skip(1);
	let preflight = argv.next().as_deref() == Some(std::ffi::OsStr::new("preflight"));
	let args: Args = if preflight {
		edda_config::try_parse_from(
			"edda-mcp-server",
			std::iter::once("edda-mcp-server".into()).chain(argv),
		)
		.map_err(|error| {
			if let Some(help) = error.downcast_ref::<clap::Error>()
				&& help.kind() == clap::error::ErrorKind::DisplayHelp
			{
				help.exit();
			}
			anyhow::anyhow!(
				"invalid MCP configuration: check --config, --server, --token-file and paired catalog options"
			)
		})?
	} else {
		edda_config::parse("edda-mcp-server")?
	};
	let config_error = |error| {
		if preflight {
			anyhow::anyhow!(
				"invalid MCP configuration: check upstream URL, transport settings and catalog database/user"
			)
		} else {
			error
		}
	};
	let base = server_url(&args).map_err(config_error)?;
	let token = reader_token(&args).map_err(|error| {
		if preflight {
			anyhow::anyhow!(
				"invalid reader credential: check --token-file contents, path and permissions"
			)
		} else {
			error
		}
	})?;
	let (bridge, inbound) = configure(args, base, token).map_err(config_error)?;
	if preflight {
		return crate::preflight::run(&bridge).await;
	}
	// Stdout is exclusively MCP JSON-RPC; credentials and raw payloads are never logged.
	if let Some(config) = inbound {
		http::serve(bridge, config).await?;
	} else {
		let server = bridge.serve(stdio()).await?;
		server.waiting().await?;
	}
	Ok(())
}

fn reader_token(args: &Args) -> Result<String> {
	if args.http_transport.http_bind.is_some() {
		http::validate_secret_file(&args.token_file)?;
	}
	let mut token = String::new();
	File::open(&args.token_file)
		.context("read token file")?
		.take(4097)
		.read_to_string(&mut token)?;
	ensure!(
		token.len() <= 4096 && !token.trim().is_empty(),
		"token file must contain 1–4096 bytes"
	);
	Ok(token)
}

fn server_url(args: &Args) -> Result<reqwest::Url> {
	let base = reqwest::Url::parse(&args.server).context("invalid server URL")?;
	ensure!(
		base.username().is_empty()
			&& base.password().is_none()
			&& base.query().is_none()
			&& base.fragment().is_none(),
		"server URL must not contain credentials/query/fragment"
	);
	ensure!(
		base.scheme() == "https" || (base.scheme() == "http" && args.allow_insecure_http),
		"HTTPS required; development LAN HTTP needs --allow-insecure-http"
	);
	Ok(base)
}

fn configure(
	args: Args,
	base: reqwest::Url,
	token: String,
) -> Result<(Bridge, Option<http::Config>)> {
	let inbound = http::Config::load(&args.http_transport, token.trim())?;
	if let Some(config) = &inbound {
		config.upstream(&base)?;
	}
	let hydration = if let Some(server) = &args.demand_server {
		if inbound.is_some() {
			http::validate_secret_file(
				args.demand_token_file
					.as_ref()
					.context("missing demand credential")?,
			)?;
		}
		let mut secret = String::new();
		File::open(
			args.demand_token_file
				.as_ref()
				.context("missing demand credential")?,
		)?
		.take(4097)
		.read_to_string(&mut secret)?;
		ensure!(
			secret.len() <= 4096 && secret.trim() != token.trim(),
			"demand and ingestion credentials must be independent and bounded"
		);
		if let Some(config) = &inbound {
			config.distinct_from(secret.trim())?;
		}
		// Validate the trusted namespace before starting, without sending intent.
		edda_cache_client::validate_namespace(&args.demand_namespace)?;
		Some(Arc::new(hydration::Hydration {
			client: if inbound.is_some() {
				edda_cache_client::DemandClient::new_direct(
					server,
					secret.trim().into(),
					args.allow_demand_loopback_http,
				)?
			} else {
				edda_cache_client::DemandClient::new(
					server,
					secret.trim().into(),
					args.allow_demand_loopback_http,
				)?
			},
			namespace: args.demand_namespace,
		}))
	} else {
		None
	};
	let mut http_client = reqwest::Client::builder()
		.connect_timeout(Duration::from_secs(3))
		.redirect(reqwest::redirect::Policy::none());
	if inbound.is_some() {
		http_client = http_client.no_proxy();
	}
	let bridge = Bridge {
		hydration,
		base,
		token: Arc::new(token.trim().into()),
		http: http_client.build()?,
		slots: Arc::new(Semaphore::new(2)),
		catalog: args
			.catalog_database
			.as_deref()
			.map(|database| {
				catalog::Catalog::new(database, args.catalog_user.as_deref().unwrap_or_default())
			})
			.transpose()?,
	};
	Ok((bridge, inbound))
}
