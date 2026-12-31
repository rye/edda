use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use edd_config::{Bindings, ConnectionSources, READER_HTTP, READER_SERVER, READER_TOKEN};
use reqwest::Url;
use std::{
	ffi::OsString,
	net::{IpAddr, SocketAddr},
	path::{Path, PathBuf},
};

const TRUSTED: &str = "--dashboard-trusted-devices";
const UNTRUSTED: &str = "--no-dashboard-trusted-devices";

#[derive(Parser)]
#[command(name = "edd-ui", about = "The web server for the Eddington dashboard")]
#[expect(
	clippy::struct_excessive_bools,
	reason = "each switch is one command-line flag"
)]
struct Args {
	/// IP address and port to listen on.
	#[arg(long, default_value = "127.0.0.1:8740")]
	bind: SocketAddr,
	/// Address of the Eddington API, as a URL. By default `server` in the table [reader].
	/// Without either, only the pages and what comes from --dashboard-database work.
	#[arg(long)]
	upstream: Option<String>,
	/// Allow an API address that begins with http:// if the API is on another computer.
	/// Nothing is encrypted then, not even the token.
	#[arg(long)]
	allow_insecure_http: bool,
	/// File with the API's reader token. By default `token_file` in the table [reader].
	#[arg(long)]
	reader_token_file: Option<PathBuf>,
	/// Let everybody who can reach this server use the dashboard without a token. This is the
	/// default without accounts if only this computer can reach --bind, such as 127.0.0.1.
	#[arg(long, overrides_with = "no_dashboard_trusted_devices")]
	dashboard_trusted_devices: bool,
	/// Let people sign in with a passkey. This is the default if the same file has the table
	/// `[edd-ingest-api.accounts]`.
	#[arg(long)]
	accounts: bool,
	/// Ask for the reader token even if only this computer can reach --bind. Use this behind a
	/// proxy if there are no accounts.
	#[arg(long, overrides_with = "dashboard_trusted_devices")]
	no_dashboard_trusted_devices: bool,
	/// Folder with the files of the old dashboard, for development. By default the built-in
	/// ones.
	#[arg(long)]
	dashboard_dir: Option<PathBuf>,
	/// Accepted for older configurations; the API scans its own directory.
	#[arg(long, hide = true)]
	dashboard_sync_dir: Option<PathBuf>,
	/// PostgreSQL database for the galaxy map and the state of the EDDN capture. If none of
	/// the four database options is set, those of the table [edd-ingest-api] are used.
	#[arg(long)]
	dashboard_database: Option<String>,
	/// PostgreSQL login for --dashboard-database. It must exist already.
	#[arg(long)]
	dashboard_maintenance_user: Option<String>,
	/// Host name or address of PostgreSQL. Without it, PGHOST or a local socket.
	#[arg(long)]
	dashboard_database_host: Option<String>,
	/// Port of PostgreSQL. Without it, PGPORT or 5432.
	#[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
	dashboard_database_port: Option<u16>,
}

/// The checked settings of the dashboard server, from [`Settings::parse_from`].
///
/// It has the paths of token files, not the tokens.
#[derive(Debug)]
pub struct Settings {
	bind: SocketAddr,
	pub(crate) upstream: Option<Url>,
	pub(crate) reader_token_file: Option<PathBuf>,
	pub(crate) trusted_devices: bool,
	pub(crate) accounts: bool,
	pub(crate) dashboard_dir: Option<PathBuf>,
	pub(crate) database: Option<Database>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Database {
	pub(crate) name: Option<String>,
	pub(crate) user: Option<String>,
	pub(crate) host: Option<String>,
	pub(crate) port: Option<u16>,
}

impl Settings {
	/// Reads the settings from the command line, the environment and `eddington.toml`.
	///
	/// `input` starts with the name of the program. In the file, the options are in the
	/// table `[edd-ui]`, and the address and token of the API can come from `[reader]`.
	/// Two things are also taken from the API's table `[edd-ingest-api]`: whether it has a
	/// table `accounts`, and its dashboard database, if none of these keys is set for the
	/// dashboard: `dashboard_database`, `dashboard_maintenance_user`,
	/// `dashboard_database_host` and `dashboard_database_port`.
	///
	/// # Errors
	/// Returns an error if an option, the file or a value is invalid. A request for help
	/// is an error too: a `clap::Error` that has the text to print.
	pub fn parse_from(input: Vec<OsString>) -> Result<Self> {
		Self::parse_in(Path::new(""), input, |key| std::env::var_os(key))
	}

	fn parse_in(
		directory: &Path,
		input: Vec<OsString>,
		env: impl Fn(&str) -> Option<OsString>,
	) -> Result<Self> {
		let input: Vec<_> = input.into_iter().map(trusted_flag).collect();
		let args: Args = edd_config::try_parse_profile_from(
			"edd-ui",
			directory,
			input.clone(),
			Bindings {
				root: &[
					READER_SERVER.with_flag("upstream"),
					READER_HTTP,
					READER_TOKEN.with_flag("reader-token-file"),
				],
				subcommand: None,
			},
			&env,
		)?;
		let files = Files::read(directory, &input[1..], &env)?;
		if args.dashboard_sync_dir.is_some() {
			eprintln!(
				"warning: dashboard_sync_dir has no effect in [edd-ui]. Set it in [edd-ingest-api]"
			);
		}
		let accounts = args.accounts || files.api_accounts;
		// The shared parser cannot pass on a `false`, so look for one in the file it used.
		let trusted_devices = if accounts {
			ensure!(
				!args.dashboard_trusted_devices,
				"dashboard_trusted_devices lets everyone in without an account: turn it off, or remove the accounts"
			);
			false
		} else if args.dashboard_trusted_devices {
			!files.distrusted || input.iter().any(|arg| arg == TRUSTED)
		} else {
			!args.no_dashboard_trusted_devices && !files.distrusted && args.bind.ip().is_loopback()
		};
		let own = Database {
			name: args.dashboard_database,
			user: args.dashboard_maintenance_user,
			host: args.dashboard_database_host,
			port: args.dashboard_database_port,
		};
		let database = if own == Database::default() {
			files.api_database
		} else {
			own
		};
		Ok(Self {
			bind: args.bind,
			upstream: args
				.upstream
				.map(|server| upstream(&server, args.allow_insecure_http))
				.transpose()?,
			reader_token_file: args.reader_token_file,
			trusted_devices,
			accounts,
			dashboard_dir: args.dashboard_dir,
			database: database.checked()?,
		})
	}

	/// Whether the settings have the address of an Eddington API.
	///
	/// Without one the server has only the pages and its own feeds. With accounts it does
	/// not have the feeds either, because it can't ask the API about sessions.
	#[must_use]
	pub fn has_upstream(&self) -> bool {
		self.upstream.is_some()
	}

	/// The address that [`Settings::run`] listens on.
	#[must_use]
	pub fn bind(&self) -> SocketAddr {
		self.bind
	}
}

/// Maps `--dashboard-trusted-devices=BOOL` to the two switches.
fn trusted_flag(arg: OsString) -> OsString {
	match arg.to_str().and_then(|arg| arg.strip_prefix(TRUSTED)) {
		Some("=true") => TRUSTED.into(),
		Some("=false") => UNTRUSTED.into(),
		_ => arg,
	}
}

/// Errors leave out the value, which may hold a credential.
fn upstream(server: &str, allow_insecure_http: bool) -> Result<Url> {
	let loopback = Url::parse(server).is_ok_and(|url| {
		url.host_str().is_some_and(|host| {
			host == "localhost"
				|| host
					.trim_matches(['[', ']'])
					.parse::<IpAddr>()
					.is_ok_and(|address| address.is_loopback())
		})
	});
	let url = edd_reader_client::server_url(server, allow_insecure_http || loopback)
		.context("invalid upstream")?;
	ensure!(
		url.path() == "/",
		"upstream must be an origin without a path"
	);
	Ok(url)
}

impl Database {
	fn checked(self) -> Result<Option<Self>> {
		if self == Self::default() {
			return Ok(None);
		}
		let (Some(name), Some(user)) = (&self.name, &self.user) else {
			bail!("dashboard database and maintenance user must be configured together");
		};
		ensure!(
			!["postgres", "template0", "template1"].contains(&name.as_str())
				&& [name, user].into_iter().all(|part| {
					!part.is_empty()
						&& !part
							.chars()
							.any(|ch| ch.is_control() || matches!(ch, ':' | '=' | '/' | '?' | '#'))
				}),
			"select a dashboard database and login using plain names"
		);
		ensure!(
			self.host.as_ref().is_none_or(|host| {
				host.parse::<IpAddr>().is_ok()
					|| (!host.is_empty()
						&& host
							.bytes()
							.all(|ch| ch.is_ascii_alphanumeric() || b".-_".contains(&ch)))
			}),
			"invalid dashboard database host"
		);
		Ok(Some(self))
	}
}

/// Settings that the shared parser cannot supply.
#[derive(Default)]
struct Files {
	/// The program's own settings turn trusted devices off.
	distrusted: bool,
	/// `[edd-ingest-api]`'s database, used when the dashboard names none.
	api_database: Database,
	/// `[edd-ingest-api.accounts]` is there.
	api_accounts: bool,
}

impl Files {
	/// Uses the shared parser's file selection, so that a file it did not choose
	/// has no effect.
	fn read(
		directory: &Path,
		args: &[OsString],
		env: &impl Fn(&str) -> Option<OsString>,
	) -> Result<Self> {
		let sources = ConnectionSources::for_launch("edd-ui", directory, args, env)?;
		let mut files = Self {
			distrusted: sources
				.config_value(&TRUSTED[2..])
				.and_then(toml::Value::as_bool)
				== Some(false),
			..Self::default()
		};
		if let Some(api) = sources.application_table("edd-ingest-api") {
			files.api_accounts = api.contains_key("accounts");
			let text = |key: &str| api.get(key).and_then(|v| v.as_str()).map(str::to_owned);
			files.api_database = Database {
				name: text("dashboard_database"),
				user: text("dashboard_maintenance_user"),
				host: text("dashboard_database_host"),
				port: api
					.get("dashboard_database_port")
					.map(|port| {
						port.as_integer()
							.and_then(|port| u16::try_from(port).ok())
							.filter(|port| *port != 0)
							.context("invalid dashboard database port")
					})
					.transpose()?,
			};
		}
		Ok(files)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn parse(args: &[&str]) -> Result<Settings> {
		Settings::parse_from(["edd-ui"].iter().chain(args).map(OsString::from).collect())
	}

	fn with_config(config: &str, args: &[&str]) -> Result<Settings> {
		let directory = tempfile::tempdir()?;
		let path = directory.path().join("eddington.toml");
		std::fs::write(&path, config)?;
		let mut input = vec!["--config", path.to_str().unwrap()];
		input.extend(args);
		parse(&input)
	}

	#[test]
	fn trusts_devices_only_on_loopback_unless_told() {
		for (args, trusted) in [
			(&[][..], true),
			(&["--bind", "0.0.0.0:8740"], false),
			(&["--bind=[::1]:0"], true),
			(&["--dashboard-trusted-devices=false"], false),
			(&["--no-dashboard-trusted-devices"], false),
			(&["--bind=0.0.0.0:1", "--dashboard-trusted-devices"], true),
			(
				&["--bind=0.0.0.0:1", "--dashboard-trusted-devices=true"],
				true,
			),
		] {
			let args: Vec<_> = ["--no-config"].iter().chain(args).copied().collect();
			assert_eq!(parse(&args).unwrap().trusted_devices, trusted, "{args:?}");
		}
	}

	#[test]
	fn accounts_replace_trusted_devices() {
		let api = "[edd-ingest-api.accounts]\ndatabase = 'accounts'\n";
		for config in [api, "[edd-ui]\naccounts = true"] {
			let settings = with_config(config, &[]).unwrap();
			assert!(settings.accounts && !settings.trusted_devices, "{config}");
			with_config(config, &["--dashboard-trusted-devices"]).unwrap_err();
		}
		let settings = with_config("[edd-ui]\naccounts = false", &[]).unwrap();
		assert!(!settings.accounts && settings.trusted_devices);
	}

	#[test]
	fn a_configured_false_is_not_lost() {
		let config = "[edd-ui]\ndashboard_trusted_devices = false";
		assert!(!with_config(config, &[]).unwrap().trusted_devices);
		assert!(
			with_config(config, &["--dashboard-trusted-devices"])
				.unwrap()
				.trusted_devices
		);
		let config = "[edd-ui]\nbind = '0.0.0.0:1'\ndashboard_trusted_devices = true";
		assert!(with_config(config, &[]).unwrap().trusted_devices);
		assert!(
			!with_config(config, &["--dashboard-trusted-devices=false"])
				.unwrap()
				.trusted_devices
		);
	}

	#[test]
	fn only_the_selected_configuration_counts() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		let write = |name: &str, text: &str| {
			let path = root.join(name);
			std::fs::create_dir_all(path.parent().unwrap()).unwrap();
			std::fs::write(path, text).unwrap();
		};
		let parse = |args: &[&str], env: Option<&str>| {
			Settings::parse_in(
				root,
				["edd-ui"].iter().chain(args).map(OsString::from).collect(),
				|key| {
					env.filter(|_| key == "EDDINGTON_CONFIG")
						.map(OsString::from)
				},
			)
		};
		let api = "[edd-ingest-api]\ndashboard_database = 'example'\n\
			dashboard_maintenance_user = 'operator'\n";
		write(
			"on.toml",
			&format!("{api}[edd-ui]\nbind = '127.0.0.1:9000'"),
		);
		write("off.toml", "[edd-ui]\ndashboard_trusted_devices = false");
		write("other.toml", api);

		// Neither a stale nor a malformed file that was not selected matters.
		for stale in ["dashboard_trusted_devices = false", "not TOML"] {
			for name in ["config.toml", "edd-ui/config.toml", "eddington.toml"] {
				write(name, stale);
			}
			for (args, env) in [
				(&["--config", "on.toml"][..], None),
				(&["--config=on.toml"], Some("off.toml")),
				(&[], Some("on.toml")),
			] {
				let settings = parse(args, env).unwrap();
				assert!(settings.trusted_devices, "{args:?}");
				assert_eq!(settings.database.unwrap().name.unwrap(), "example");
			}
			let settings = parse(&["--config", "off.toml"], None).unwrap();
			assert!(!settings.trusted_devices);
			assert!(parse(&["--no-config"], None).unwrap().trusted_devices);
		}
		parse(&[], None).unwrap_err();

		// Without its own table, the program falls back to its separate file.
		std::fs::remove_file(root.join("config.toml")).unwrap();
		write("edd-ui/config.toml", "dashboard_trusted_devices = false");
		let settings = parse(&["--config", "other.toml"], None).unwrap();
		assert!(!settings.trusted_devices);
		assert_eq!(settings.database.unwrap().name.unwrap(), "example");
		// `config.toml` comes first, so the separate file is not read.
		write("config.toml", "bind = '127.0.0.1:9001'");
		let settings = parse(&["--config", "other.toml"], None).unwrap();
		assert!(settings.trusted_devices);
	}

	#[test]
	fn shared_settings_fill_in_the_upstream_and_database() {
		let config = "[reader]\nserver = 'https://api.example.test'\n\
			[edd-ingest-api]\ndashboard_database = 'example'\n\
			dashboard_maintenance_user = 'operator'\ndashboard_database_port = 5433\n\
			[edd-ui]\nbind = '127.0.0.1:9000'";
		let settings = with_config(config, &[]).unwrap();
		assert_eq!(settings.bind(), "127.0.0.1:9000".parse().unwrap());
		assert_eq!(
			settings.upstream.unwrap().as_str(),
			"https://api.example.test/"
		);
		let database = settings.database.unwrap();
		assert_eq!(database.name.as_deref(), Some("example"));
		assert_eq!(database.port, Some(5433));
		let settings = with_config(
			config,
			&[
				"--upstream=http://127.0.0.1:1",
				"--dashboard-database=other",
				"--dashboard-maintenance-user=reader",
			],
		)
		.unwrap();
		assert_eq!(settings.upstream.unwrap().as_str(), "http://127.0.0.1:1/");
		let database = settings.database.unwrap();
		assert_eq!(
			(database.name.as_deref(), database.port),
			(Some("other"), None)
		);
	}

	#[test]
	fn refuses_unsafe_upstreams_without_repeating_them() {
		for server in [
			"http://api.example.test",
			"https://user:hunter2@api.example.test",
			"https://api.example.test/path",
			"https://api.example.test?hunter2",
			"ftp://127.0.0.1",
		] {
			let error = parse(&["--no-config", "--upstream", server]).unwrap_err();
			assert!(!format!("{error:#}").contains("hunter2"));
		}
		let insecure = [
			"--no-config",
			"--allow-insecure-http",
			"--upstream=http://api.example.test",
		];
		parse(&insecure).unwrap();
		parse(&["--no-config", "--dashboard-database=only"]).unwrap_err();
	}
}
