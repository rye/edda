use clap::Parser;
use std::{net::SocketAddr, path::PathBuf};
#[derive(Parser)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
#[command(
	about = "Edda private journal ingestion prototype; optional direct HTTPS or separately managed TLS proxy"
)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "independent switches preserve the established CLI flags"
)]
pub(crate) struct Args {
	/// Local dashboard access without a reader token. Only enable on a trusted network.
	#[arg(long)]
	pub(crate) dashboard_trusted_devices: bool,
	/// Database monitored and maintained by the dashboard (independent of public search).
	#[arg(long, requires = "dashboard_maintenance_user")]
	pub(crate) dashboard_database: Option<String>,
	/// Existing PostgreSQL operator login; no roles or grants are created by the API.
	#[arg(long, requires = "dashboard_database")]
	pub(crate) dashboard_maintenance_user: Option<String>,
	/// Optional PostgreSQL host name or address for the dashboard database.
	#[arg(long, requires_all = ["dashboard_database", "dashboard_maintenance_user"])]
	pub(crate) dashboard_database_host: Option<String>,
	/// Optional PostgreSQL port for the dashboard database.
	#[arg(long, requires_all = ["dashboard_database", "dashboard_maintenance_user"], value_parser = clap::value_parser!(u16).range(1..))]
	pub(crate) dashboard_database_port: Option<u16>,
	/// Optional read-only EDDN inspector over this galaxy-sync root's acknowledged queue.
	#[arg(long)]
	pub(crate) dashboard_sync_dir: Option<PathBuf>,
	/// Public galaxy database; uses a separately provisioned restricted reader by default.
	#[arg(long, requires = "galaxy_user")]
	pub(crate) galaxy_database: Option<String>,
	#[arg(long, requires = "galaxy_database")]
	pub(crate) galaxy_user: Option<String>,
	/// Optional PostgreSQL host name or address for the galaxy database.
	#[arg(long, requires = "galaxy_database")]
	pub(crate) galaxy_database_host: Option<String>,
	/// Optional PostgreSQL port for the galaxy database.
	#[arg(long, requires = "galaxy_database", value_parser = clap::value_parser!(u16).range(1..))]
	pub(crate) galaxy_database_port: Option<u16>,
	/// Allow a privileged login for legacy galaxy queries, skipping the reader capability audit.
	#[arg(
		long,
		requires = "galaxy_database",
		conflicts_with = "galaxy_market_ledger"
	)]
	pub(crate) galaxy_allow_privileged_login: bool,
	/// Explicit tiered galaxy cutover. Refresh this measured external market ledger
	/// independently; a missing/stale ledger refuses tiered market queries.
	#[arg(long, requires_all = ["galaxy_database", "galaxy_user"])]
	pub(crate) galaxy_market_ledger: Option<PathBuf>,
	#[arg(long, default_value = "127.0.0.1:8733")]
	pub(crate) bind: SocketAddr,
	/// Optional direct HTTPS; both PEM files are required. Server key verification is Unix-first.
	#[arg(long, requires = "tls_key_file")]
	pub(crate) tls_cert_file: Option<PathBuf>,
	#[arg(long, requires = "tls_cert_file")]
	pub(crate) tls_key_file: Option<PathBuf>,
	#[arg(long)]
	pub(crate) data_dir: PathBuf,
	/// Explicit private SQL commander config. Requires offline prepare-api;
	/// legacy filesystem-only authority remains the default.
	#[arg(long)]
	pub(crate) commander_sql_config: Option<PathBuf>,
	/// Explicit filesystem replay parser. SQL authorities retain their declared version.
	#[arg(long, value_parser = clap::value_parser!(u32).range(1..=i64::from(edda_commander::MATERIAL_NEUTRAL_PARSER_VERSION)), conflicts_with = "commander_sql_config")]
	pub(crate) journal_parser_version: Option<u32>,
	/// Optional source-age policy for private reads. Receipt age never establishes freshness.
	#[arg(long)]
	pub(crate) private_source_max_age_seconds: Option<std::num::NonZeroU32>,
	/// Transport-only collector credential. Does not authorize private reads.
	#[arg(long)]
	pub(crate) token_file: PathBuf,
	/// Independent private-reader credential for context, inventory, body, opportunities and events.
	#[arg(
		long,
		required_unless_present = "allow_shared_credentials_for_development"
	)]
	pub(crate) reader_token_file: Option<PathBuf>,
	/// Isolated loopback compatibility only: explicitly allow the historical shared collector/reader bearer.
	#[arg(long)]
	pub(crate) allow_shared_credentials_for_development: bool,
	/// Independent read-only credential for the minimal cache-interest endpoint.
	#[arg(long)]
	pub(crate) interest_token_file: Option<PathBuf>,
	/// Optional private version1 previous-credential overlap document. Maximum grace is 24 hours.
	#[arg(long)]
	pub(crate) credential_overlap_file: Option<PathBuf>,
	#[arg(long, default_value = "local")]
	pub(crate) commander_id: String,
	#[arg(long)]
	pub(crate) collector_id: String,
	/// Deprecated: speech delivery has moved to the separate edda-events-client.
	#[arg(long)]
	pub(crate) speak_exploration: bool,
}

pub(crate) struct Services {
	pub eddn: Option<edda_eddn::Config>,
	pub maintenance: Option<edda_galaxy_sync::maintenance::Settings>,
}

pub(crate) fn parse_from(
	input: impl IntoIterator<Item = std::ffi::OsString>,
) -> anyhow::Result<(Args, Services)> {
	let (args, (eddn, maintenance)) = edda_config::try_parse_with_tables_from::<
		Args,
		edda_eddn::Config,
		edda_galaxy_sync::maintenance::Settings,
	>("edda-ingest-api", ("eddn", "maintenance"), input)?;
	Ok((
		args,
		Services {
			eddn: eddn.map(|(mut config, directory)| {
				config.rebase(&directory);
				config
			}),
			maintenance: maintenance.map(|(mut config, directory)| {
				config.rebase(&directory);
				config
			}),
		},
	))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::dashboard::tests::Fixture;
	use std::{ffi::OsString, fs, path::Path};

	#[test]
	fn eddn_table_rejects_unknown_settings() -> anyhow::Result<()> {
		let directory = tempfile::tempdir()?;
		let path = directory.path().join("edda.toml");
		let settings = r#"
[edda-ingest-api]
data_dir = "data"
token_file = "collector.token"
reader_token_file = "reader.token"
collector_id = "fixture"
"#;
		for table in [
			"[edda-ingest-api.eddn]\nspool_rooot = 'spool'",
			"[edda-ingest-api.eddnn]\nspool_root = 'spool'",
			"[edda-ingest-api-typo]",
		] {
			fs::write(&path, format!("{settings}\n{table}\n"))?;
			assert!(
				parse_from([
					"edda-ingest-api".into(),
					"--config".into(),
					path.clone().into_os_string(),
				])
				.is_err()
			);
		}
		Ok(())
	}

	#[test]
	fn shared_api_table_resolves_the_same_args_as_flat_config() -> anyhow::Result<()> {
		let directory = tempfile::tempdir()?;
		let flat = directory.path().join("config.toml");
		let shared = directory.path().join("edda.toml");
		let settings = r#"
bind = "127.0.0.1:9876"
data_dir = "example-data"
token_file = "collector.token"
reader_token_file = "reader.token"
collector_id = "example-collector"
dashboard_trusted_devices = true
dashboard_database = "example_dashboard_db"
dashboard_maintenance_user = "example_dashboard_operator"
dashboard_sync_dir = "example-sync"
galaxy_database = "example_galaxy_db"
galaxy_user = "example_galaxy_reader"
"#;
		fs::write(&flat, settings)?;
		fs::write(
			&shared,
			format!(
				"[edda-ingest-api]{settings}\n[edda-events-client]\nspeak=true\n[reader]\ntoken_file='other-reader.token'\n"
			),
		)?;
		let resolve = |path: &Path| {
			edda_config::try_parse_from::<Args>(
				"edda-ingest-api",
				[
					OsString::from("edda-ingest-api"),
					OsString::from("--config"),
					path.as_os_str().to_owned(),
				],
			)
		};
		let args = resolve(&shared)?;
		assert_eq!(args, resolve(&flat)?);
		assert_eq!(args.bind.port(), 9876);
		assert_eq!(args.data_dir, directory.path().join("example-data"));
		assert_eq!(
			args.reader_token_file,
			Some(directory.path().join("reader.token"))
		);
		Ok(())
	}

	#[test]
	fn galaxy_pool_flags_require_database_and_keep_tiered_strict() -> anyhow::Result<()> {
		use clap::error::ErrorKind;
		let parse = |flags: &[&str]| {
			Args::try_parse_from(
				[
					"edda-ingest-api",
					"--data-dir=synthetic",
					"--token-file=synthetic.token",
					"--reader-token-file=synthetic.reader",
					"--collector-id=fixture",
				]
				.into_iter()
				.chain(flags.iter().copied()),
			)
		};
		for flag in [
			"--galaxy-database-host=db.example.invalid",
			"--galaxy-database-port=6543",
			"--galaxy-allow-privileged-login",
		] {
			assert_eq!(
				parse(&[flag]).err().unwrap().kind(),
				ErrorKind::MissingRequiredArgument
			);
		}
		let args = parse(&["--galaxy-database=galaxy_fixture", "--galaxy-user=reader"])?;
		assert_eq!(args.galaxy_database_host, None);
		assert_eq!(args.galaxy_database_port, None);
		assert!(!args.galaxy_allow_privileged_login);
		let result = parse(&[
			"--galaxy-database=galaxy_fixture",
			"--galaxy-user=reader",
			"--galaxy-market-ledger=ledger.json",
			"--galaxy-allow-privileged-login",
		]);
		assert_eq!(result.err().unwrap().kind(), ErrorKind::ArgumentConflict);
		Ok(())
	}

	#[test]
	fn galaxy_pool_config_accepts_flat_toml() -> anyhow::Result<()> {
		let fixture = Fixture::new();
		let config = fixture.0.join("config.toml");
		std::fs::write(
			&config,
			r#"
data_dir = "synthetic"
token_file = "synthetic.token"
reader_token_file = "synthetic.reader"
collector_id = "fixture"
galaxy_database = "galaxy_fixture"
galaxy_user = "owner_fixture"
galaxy_database_host = "db.example.invalid"
galaxy_database_port = 6543
galaxy_allow_privileged_login = true
"#,
		)?;
		let args = edda_config::try_parse_from::<Args>(
			"edda-ingest-api",
			[
				"edda-ingest-api".into(),
				"--config".into(),
				config.into_os_string(),
			],
		)?;
		assert_eq!(
			args.galaxy_database_host.as_deref(),
			Some("db.example.invalid")
		);
		assert_eq!(args.galaxy_database_port, Some(6543));
		assert!(args.galaxy_allow_privileged_login);
		Ok(())
	}

	#[test]
	fn remote_dashboard_database_config_accepts_toml_and_cli_overrides() -> anyhow::Result<()> {
		let fixture = Fixture::new();
		let config = fixture.0.join("config.toml");
		let values = r#"
data_dir = "synthetic"
token_file = "synthetic.token"
reader_token_file = "synthetic.reader"
collector_id = "fixture"
dashboard_database = "galaxy_fixture"
dashboard_maintenance_user = "dashboard_fixture"
dashboard_database_host = "db.example.invalid"
dashboard_database_port = 6543
"#;
		std::fs::write(&config, values)?;
		let parse = |overrides: &[&str]| {
			let mut args = vec![
				"edda-ingest-api".into(),
				"--config".into(),
				config.clone().into_os_string(),
			];
			args.extend(overrides.iter().map(std::ffi::OsString::from));
			edda_config::try_parse_from::<Args>("edda-ingest-api", args)
		};
		let args = parse(&[])?;
		assert_eq!(
			args.dashboard_database_host.as_deref(),
			Some("db.example.invalid")
		);
		assert_eq!(args.dashboard_database_port, Some(6543));
		let args = parse(&[
			"--dashboard-database-host=localhost",
			"--dashboard-database-port=5544",
		])?;
		assert_eq!(args.dashboard_database_host.as_deref(), Some("localhost"));
		assert_eq!(args.dashboard_database_port, Some(5544));
		assert!(parse(&["--dashboard-database-port=0"]).is_err());

		std::fs::write(
			&config,
			format!("{values}\ndashboard_database_password = 'fixture'\n"),
		)?;
		assert!(
			parse(&[])
				.err()
				.unwrap()
				.to_string()
				.contains("unknown configuration key")
		);
		Ok(())
	}
}
