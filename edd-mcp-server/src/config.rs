use edd_config::{
	Bindings, CATALOG_DATABASE, CATALOG_USER, DEMAND_HTTP, DEMAND_NAMESPACE, DEMAND_SERVER,
	DEMAND_TOKEN, READER_COMMANDER, READER_HTTP, READER_SERVER, READER_TOKEN,
};

pub(crate) const CONNECTION: Bindings<'static> = Bindings {
	root: &[
		READER_SERVER,
		READER_TOKEN,
		READER_HTTP,
		READER_COMMANDER,
		CATALOG_DATABASE,
		CATALOG_USER,
		DEMAND_SERVER,
		DEMAND_TOKEN,
		DEMAND_NAMESPACE,
		DEMAND_HTTP,
	],
	subcommand: None,
};

use crate::http;
use clap::Parser;
use edd_domain::CommanderId;
use std::path::PathBuf;
#[derive(Parser)]
#[command(
	about = "Let an AI assistant ask Eddington questions, as an MCP server on standard input and output or over HTTP",
	after_help = "To only check whether the API and the material catalog can be read, run: eddington mcp preflight [OPTIONS]"
)]
pub(crate) struct Args {
	#[command(flatten)]
	pub(crate) http_transport: http::Options,
	/// Address of the Eddington API, as a URL.
	#[arg(long, default_value = "http://127.0.0.1:8733")]
	pub(crate) server: String,
	/// File with the API's reader token.
	#[arg(long)]
	pub(crate) token_file: PathBuf,
	/// Allow an API address that begins with http://. Nothing is encrypted then, not even
	/// the token.
	#[arg(long)]
	pub(crate) allow_insecure_http: bool,
	/// ID of the commander that a question is about if it names none. Needed for
	/// --event-state-dir if the API has several commanders.
	#[arg(long)]
	pub(crate) commander: Option<CommanderId>,
	/// PostgreSQL database with the material catalog. Without it, the few
	/// tools that need it fail, and all others work.
	#[arg(long, requires = "catalog_user")]
	pub(crate) catalog_database: Option<String>,
	/// PostgreSQL login for the material catalog. It must only be able to read. Owners and
	/// administrators are refused.
	#[arg(long, requires = "catalog_database")]
	pub(crate) catalog_user: Option<String>,
	/// Address of the cache controller, as a URL. An assistant can ask it for more detail
	/// in the material catalog. Without it, such requests are not passed on.
	#[arg(long, requires = "demand_token_file")]
	pub(crate) demand_server: Option<String>,
	/// File with the token for the cache controller. It must not be the reader token.
	#[arg(long, requires = "demand_server")]
	pub(crate) demand_token_file: Option<PathBuf>,
	/// Name of this server in its requests to the cache controller, so that a repeated
	/// request is recognized. It gives no rights.
	#[arg(long, default_value = "local-mcp")]
	pub(crate) demand_namespace: String,
	/// Allow an address of the cache controller that begins with http://, if it is on this
	/// computer.
	#[arg(long)]
	pub(crate) allow_demand_loopback_http: bool,
	/// Let assistants subscribe to journal events, which are then sent to the web address
	/// that they give. This folder keeps the subscriptions, for one server at a time. Not
	/// with --http-bind. Without it, there are no subscriptions.
	#[arg(long, conflicts_with = "http_bind")]
	pub(crate) event_state_dir: Option<PathBuf>,
	/// File in which a supervising role reads the event stream's state.
	#[arg(long, requires = "event_state_dir", hide = true)]
	pub(crate) event_status_file: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::{ffi::OsString, fs, path::Path};

	fn parse(directory: &Path, args: &[&str], env: &[(&str, &str)]) -> anyhow::Result<Args> {
		edd_config::try_parse_profile_from(
			"edd-mcp-server",
			directory,
			std::iter::once("edd-mcp-server")
				.chain(args.iter().copied())
				.map(OsString::from),
			CONNECTION,
			|key| {
				env.iter()
					.find(|(name, _)| *name == key)
					.map(|(_, value)| (*value).into())
			},
		)
	}

	#[test]
	fn catalog_connection_precedence_keeps_direct_defaults() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		let cli_reader = "--token-file=cli.token";
		let defaults = parse(root, &[cli_reader], &[]).unwrap();
		assert_eq!(defaults.catalog_database, None);
		assert_eq!(defaults.catalog_user, None);
		assert_eq!(defaults.server, "http://127.0.0.1:8733");

		fs::write(
			root.join("eddington.toml"),
			"[catalog]\ndatabase='profile_db'\nuser='profile_user'",
		)
		.unwrap();
		let profile = parse(root, &[cli_reader], &[("PGDATABASE", "management_db")]).unwrap();
		assert_eq!(profile.catalog_database.as_deref(), Some("profile_db"));
		assert_eq!(profile.catalog_user.as_deref(), Some("profile_user"));

		fs::write(
			root.join("config.toml"),
			"catalog_database='config_db'\ncatalog_user='config_user'",
		)
		.unwrap();
		let config = parse(root, &[cli_reader], &[]).unwrap();
		assert_eq!(config.catalog_database.as_deref(), Some("config_db"));
		assert_eq!(config.catalog_user.as_deref(), Some("config_user"));

		let env = [
			("EDDINGTON_CATALOG_DATABASE", "env_db"),
			("EDDINGTON_CATALOG_USER", "env_user"),
		];
		let environment = parse(root, &[cli_reader], &env).unwrap();
		assert_eq!(environment.catalog_database.as_deref(), Some("env_db"));
		assert_eq!(environment.catalog_user.as_deref(), Some("env_user"));
		let explicit = parse(
			root,
			&[
				cli_reader,
				"--catalog-database",
				"cli_db",
				"--catalog-user=cli_user",
			],
			&env,
		)
		.unwrap();
		assert_eq!(explicit.catalog_database.as_deref(), Some("cli_db"));
		assert_eq!(explicit.catalog_user.as_deref(), Some("cli_user"));
	}

	#[test]
	fn reader_and_demand_token_files_do_not_cross_roles() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		fs::write(
			root.join("eddington.toml"),
			"[reader]\ntoken_file='reader.token'",
		)
		.unwrap();
		let reader = parse(root, &[], &[]).unwrap();
		assert_eq!(reader.token_file, root.join("reader.token"));
		assert!(reader.demand_token_file.is_none());
		assert!(parse(root, &["--demand-server=https://example.test"], &[]).is_err());

		fs::write(
			root.join("eddington.toml"),
			"[demand]\nserver='https://example.test'\ntoken_file='demand.token'",
		)
		.unwrap();
		assert!(parse(root, &[], &[]).is_err());
		let demand = parse(root, &["--token-file=cli.token"], &[]).unwrap();
		assert_eq!(demand.token_file, Path::new("cli.token"));
		assert_eq!(demand.demand_token_file, Some(root.join("demand.token")));
	}

	#[test]
	fn example_profile_resolves_mcp_options() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		fs::write(
			root.join("example.toml"),
			include_str!("../../eddington.example.toml"),
		)
		.unwrap();
		let args = parse(root, &["--profile=example.toml"], &[]).unwrap();
		assert_eq!(args.server, "http://127.0.0.1:8733");
		assert_eq!(args.token_file, root.join("path/to/reader.token"));
		assert_eq!(args.catalog_database.as_deref(), Some("example_catalog_db"));
		assert_eq!(args.catalog_user.as_deref(), Some("example_catalog_reader"));
		assert_eq!(
			args.demand_token_file,
			Some(root.join("path/to/demand.token"))
		);
		assert_eq!(args.demand_namespace, "example-mcp");
		assert!(args.allow_insecure_http && args.allow_demand_loopback_http);
	}

	#[test]
	fn mcp_table_combines_app_settings_with_reader_defaults() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		fs::write(
			root.join("eddington.toml"),
			"[reader]\ntoken_file='reader.token'\n[edd-mcp-server]\ndemand_namespace='app-mcp'\n[edd-events-client]\nspeak=true",
		)
		.unwrap();
		let args = parse(root, &[], &[]).unwrap();
		assert_eq!(args.demand_namespace, "app-mcp");
		assert_eq!(args.token_file, root.join("reader.token"));
	}
}
