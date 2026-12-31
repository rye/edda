use crate::{
	Bridge, catalog,
	commander::Choice,
	config::{Args, CONNECTION},
	http, hydration,
	push::{self, EventServer, Push},
};
use anyhow::{Context, Result, ensure};
use edd_reader_client::{ReaderToken, ServerUrlError, TokenFileError};
use rmcp::{ServiceExt, transport::stdio};
use std::{fs::File, io::Read, sync::Arc, time::Duration};
use tokio::sync::Semaphore;
/// Runs the MCP server.
///
/// On standard input and output it runs until the client disconnects, and with HTTP until
/// Ctrl+C.
///
/// `input` is the whole command line, including the name of the program. If its first
/// argument is `preflight`, the server does not start. The function then checks the
/// settings, the reader token and the catalog if one is set, and prints the result on
/// standard error.
///
/// Invalid arguments and `--help` print their message and end the process. With
/// `preflight`, invalid arguments are returned as an error instead.
///
/// # Errors
/// Returns an error if a setting or a token file is invalid, if the transport fails, or
/// if a check of `preflight` fails. Errors of `preflight` leave out the values, which can
/// be private.
pub async fn run_cli(mut input: Vec<std::ffi::OsString>) -> Result<()> {
	let preflight = input.get(1).is_some_and(|arg| arg == "preflight");
	let args: Args = if preflight {
		input.remove(1);
		edd_config::try_parse_profile_from(
			"edd-mcp-server",
			std::path::Path::new(""),
			input,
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
				"invalid MCP configuration: check --config, --profile, --server and --token-file, and give --catalog-database and --catalog-user together. To see the exact problem, run `eddington mcp` with the same options"
			)
		})?
	} else {
		edd_config::parse_or_exit(edd_config::try_parse_profile_from(
			"edd-mcp-server",
			std::path::Path::new(""),
			input,
			CONNECTION,
			|key| std::env::var_os(key),
		))?
	};
	let config_error = |error| {
		if preflight {
			anyhow::anyhow!(
				"invalid MCP configuration: check --server, the --http options, --catalog-database and --catalog-user. To see the exact problem, run `eddington mcp` with the same options"
			)
		} else {
			error
		}
	};
	let base = server_url(&args).map_err(config_error)?;
	let token = reader_token(&args).map_err(|error| {
		if preflight {
			anyhow::anyhow!(
				"invalid reader credential: check the path, the content and the permissions of --token-file"
			)
		} else {
			error
		}
	})?;
	let events = args
		.event_state_dir
		.clone()
		.map(|directory| (directory, args.event_status_file.clone()));
	let (mut bridge, inbound) = configure(args, base, token).map_err(config_error)?;
	if preflight {
		return crate::preflight::run(&bridge).await;
	}
	// Stdout is exclusively MCP JSON-RPC; credentials and raw payloads are never logged.
	if let Some(config) = inbound {
		http::serve(bridge, config).await?;
	} else if let Some((directory, status_file)) = events {
		let push = Arc::new(Push::open(&directory, status_file)?);
		bridge.push = Some(Arc::clone(&push));
		let delivery = tokio::spawn(push::run(bridge.clone(), Arc::clone(&push)));
		let server = EventServer { bridge, push }.serve(stdio()).await?;
		server.waiting().await?;
		delivery.abort();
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
	edd_reader_client::read_token_file(&args.token_file).map_err(|error| match error {
		TokenFileError::Open(error) => {
			anyhow::Error::new(error).context("cannot read the token file")
		}
		TokenFileError::Read(error) => error.into(),
		TokenFileError::TooLarge | TokenFileError::Empty => {
			anyhow::anyhow!("the token file must have 1 to 4096 bytes")
		}
	})
}

fn server_url(args: &Args) -> Result<reqwest::Url> {
	edd_reader_client::server_url(&args.server, args.allow_insecure_http).map_err(|error| {
		match error {
			ServerUrlError::Parse(error) => anyhow::Error::new(error).context("invalid server URL"),
			ServerUrlError::PrivateComponents => {
				anyhow::anyhow!("the address in --server must have no login, query or fragment")
			}
			ServerUrlError::Scheme => {
				anyhow::anyhow!(
					"HTTPS required; use --allow-insecure-http only for local development"
				)
			}
		}
	})
}

fn configure(
	args: Args,
	base: reqwest::Url,
	token: ReaderToken,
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
			"the token of the cache controller must not be the reader token, and have at most 4096 bytes"
		);
		if let Some(config) = &inbound {
			config.distinct_from(secret.trim())?;
		}
		// Validate the trusted namespace before starting, without sending intent.
		edd_cache_client::validate_namespace(&args.demand_namespace)?;
		Some(Arc::new(hydration::Hydration {
			client: if inbound.is_some() {
				edd_cache_client::DemandClient::new_direct(
					server,
					secret.trim().into(),
					args.allow_demand_loopback_http,
				)?
			} else {
				edd_cache_client::DemandClient::new(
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
		edd_reader_client::client_builder().connect_timeout(Duration::from_secs(3));
	if inbound.is_some() {
		http_client = http_client.no_proxy();
	}
	let bridge = Bridge {
		push: None,
		hydration,
		base,
		token: Arc::new(token),
		http: http_client.build()?,
		slots: Arc::new(Semaphore::new(2)),
		commander: Choice::new(args.commander),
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
