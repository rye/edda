use crate::{
	Bridge, catalog,
	config::{Args, CONNECTION},
	http, hydration,
};
use anyhow::{Context, Result, ensure};
use edda_reader_client::{ReaderToken, ServerUrlError, TokenFileError};
use rmcp::{ServiceExt, transport::stdio};
use std::{fs::File, io::Read, sync::Arc, time::Duration};
use tokio::sync::Semaphore;
/// # Errors
///
/// Returns an error if startup, configuration, or serving fails.
pub async fn run() -> Result<()> {
	let mut command_line = std::env::args_os().skip(1);
	let preflight = command_line.next().as_deref() == Some(std::ffi::OsStr::new("preflight"));
	let args: Args = if preflight {
		edda_config::try_parse_profile_from(
			"edda-mcp-server",
			std::path::Path::new(""),
			std::iter::once("edda-mcp-server".into()).chain(command_line),
			CONNECTION,
			|key| std::env::var_os(key),
		)
		.map_err(|error| {
			if let Some(help) = error.downcast_ref::<clap::Error>()
				&& help.kind() == clap::error::ErrorKind::DisplayHelp
			{
				help.exit();
			}
			anyhow::anyhow!(
				"invalid MCP configuration: check --config, --profile, --server, --token-file and paired catalog options"
			)
		})?
	} else {
		edda_config::parse_or_exit(edda_config::try_parse_profile(
			"edda-mcp-server",
			CONNECTION,
		))?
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
	let (bridge, inbound) = configure(args, base, &token).map_err(config_error)?;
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

fn reader_token(args: &Args) -> Result<ReaderToken> {
	if args.http_transport.http_bind.is_some() {
		http::validate_secret_file(&args.token_file)?;
	}
	edda_reader_client::read_token_file(&args.token_file).map_err(|error| match error {
		TokenFileError::Open(error) => anyhow::Error::new(error).context("read token file"),
		TokenFileError::Read(error) => error.into(),
		TokenFileError::TooLarge | TokenFileError::Empty => {
			anyhow::anyhow!("token file must contain 1–4096 bytes")
		}
	})
}

fn server_url(args: &Args) -> Result<reqwest::Url> {
	edda_reader_client::server_url(&args.server, args.allow_insecure_http).map_err(|error| {
		match error {
			ServerUrlError::Parse(error) => anyhow::Error::new(error).context("invalid server URL"),
			ServerUrlError::PrivateComponents => {
				anyhow::anyhow!("server URL must not contain credentials/query/fragment")
			}
			ServerUrlError::Scheme => {
				anyhow::anyhow!("HTTPS required; development LAN HTTP needs --allow-insecure-http")
			}
		}
	})
}

fn configure(
	args: Args,
	base: reqwest::Url,
	token: &ReaderToken,
) -> Result<(Bridge, Option<http::Config>)> {
	let inbound = http::Config::load(&args.http_transport, token.expose_secret())?;
	if inbound.is_some() {
		http::Config::validate_upstream(&base)?;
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
			secret.len() <= 4096 && secret.trim() != token.expose_secret(),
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
	let mut http_client =
		edda_reader_client::client_builder().connect_timeout(Duration::from_secs(3));
	if inbound.is_some() {
		http_client = http_client.no_proxy();
	}
	let bridge = Bridge {
		hydration,
		base,
		token: Arc::new(token.expose_secret().into()),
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
