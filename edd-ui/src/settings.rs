use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use edd_config::{Bindings, READER_HTTP, READER_SERVER, READER_TOKEN};
use reqwest::Url;
use std::{
	ffi::OsString,
	net::{IpAddr, SocketAddr},
	path::{Path, PathBuf},
};

const TRUSTED: &str = "--dashboard-trusted-devices";
const UNTRUSTED: &str = "--no-dashboard-trusted-devices";

#[derive(Parser)]
#[command(name = "edd-ui", about = "Serve the Eddington dashboard")]
struct Args {
	/// IP address and port to listen on
	#[arg(long, default_value = "127.0.0.1:8740")]
	bind: SocketAddr,
	/// HTTP(S) origin of the Rust API; defaults to the shared reader server
	#[arg(long)]
	upstream: Option<String>,
	/// Allow plain HTTP to an upstream that is not on this machine
	#[arg(long)]
	allow_insecure_http: bool,
	/// File with the API's reader token
	#[arg(long)]
	reader_token_file: Option<PathBuf>,
	/// Allow every dashboard action without a token; the default on a loopback address
	#[arg(long, overrides_with = "no_dashboard_trusted_devices")]
	dashboard_trusted_devices: bool,
	/// Require the reader token, also on a loopback address
	#[arg(long, overrides_with = "dashboard_trusted_devices")]
	no_dashboard_trusted_devices: bool,
	/// Serve the legacy dashboard from this directory instead of the built-in copy
	#[arg(long)]
	dashboard_dir: Option<PathBuf>,
	/// Accepted for older configurations; the API scans its own directory
	#[arg(long, hide = true)]
	dashboard_sync_dir: Option<PathBuf>,
	/// Galaxy database for the explorer and EDDN status feeds
	#[arg(long)]
	dashboard_database: Option<String>,
	/// Existing PostgreSQL login for that database
	#[arg(long)]
	dashboard_maintenance_user: Option<String>,
	#[arg(long)]
	dashboard_database_host: Option<String>,
	#[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
	dashboard_database_port: Option<u16>,
}

/// Validated dashboard settings. Credentials stay in their files.
#[derive(Debug)]
pub struct Settings {
	bind: SocketAddr,
	pub(crate) upstream: Option<Url>,
	pub(crate) reader_token_file: Option<PathBuf>,
	pub(crate) trusted_devices: bool,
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
	/// Reads the command line, `[edd-ui]` and the shared `[reader]` settings.
	/// `input` starts with the program name.
	///
	/// # Errors
	/// Returns an error if an option, the configuration file or a value is
	/// invalid. Help and version requests are `clap::Error`s.
	pub fn parse_from(input: Vec<OsString>) -> Result<Self> {
		let input: Vec<_> = input.into_iter().map(trusted_flag).collect();
		let args: Args = edd_config::try_parse_profile_from(
			"edd-ui",
			Path::new(""),
			input.clone(),
			Bindings {
				root: &[
					READER_SERVER.with_flag("upstream"),
					READER_HTTP,
					READER_TOKEN.with_flag("reader-token-file"),
				],
				subcommand: None,
			},
			|key| std::env::var_os(key),
		)?;
		let files = Files::read(&input)?;
		if args.dashboard_sync_dir.is_some() {
			eprintln!(
				"warning: dashboard_sync_dir has no effect in edd-ui; set it in [edd-ingest-api]"
			);
		}
		// The shared parser cannot pass on a `false`, so look for one in the files.
		let trusted_devices = if args.dashboard_trusted_devices {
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
			dashboard_dir: args.dashboard_dir,
			database: database.checked()?,
		})
	}

	/// Whether a role can route browser requests to the API.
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
	/// A file that applies to this program turns trusted devices off.
	distrusted: bool,
	/// `[edd-ingest-api]`'s database, used when the dashboard names none.
	api_database: Database,
}

impl Files {
	fn read(input: &[OsString]) -> Result<Self> {
		let options: Vec<_> = input.iter().take_while(|arg| *arg != "--").collect();
		if options.iter().any(|arg| *arg == "--no-config") {
			return Ok(Self::default());
		}
		let selected = options
			.iter()
			.enumerate()
			.find_map(|(index, arg)| {
				if *arg == "--config" {
					return options.get(index + 1).map(PathBuf::from);
				}
				arg.to_str()?.strip_prefix("--config=").map(PathBuf::from)
			})
			.or_else(|| edd_config::environment("EDDINGTON_CONFIG").map(PathBuf::from));
		let shared = match selected {
			Some(path) => Some(path),
			None => edd_config::discover_shared(Path::new(""))?,
		};
		let mut files = Self::default();
		if let Some(path) = shared {
			let table = read(&path)?;
			files.distrusted = distrusts(&table)
				|| ["edd-ui", "edda-ui"]
					.iter()
					.filter_map(|name| table.get(*name)?.as_table())
					.any(distrusts);
			if let Some(api) = ["edd-ingest-api", "edda-ingest-api"]
				.iter()
				.find_map(|name| table.get(*name)?.as_table())
			{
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
		}
		// Per-application files that the shared parser may fall back to.
		for path in [
			"config.toml",
			"edd-ui/config.toml",
			"apps/edd-ui/config.toml",
			"edda-ui/config.toml",
			"apps/edda-ui/config.toml",
		] {
			let path = Path::new(path);
			if path.is_file() {
				files.distrusted |= distrusts(&read(path)?);
			}
		}
		Ok(files)
	}
}

fn distrusts(table: &toml::Table) -> bool {
	table.iter().any(|(key, value)| {
		key.replace('-', "_") == "dashboard_trusted_devices" && value.as_bool() == Some(false)
	})
}

fn read(path: &Path) -> Result<toml::Table> {
	// Diagnostics leave out the content. The shared parser has checked the size.
	let source = std::fs::read_to_string(path).context("cannot read the configuration file")?;
	toml::from_str(&source).map_err(|_| anyhow::anyhow!("invalid configuration file"))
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
		assert!(parse(&insecure).is_ok());
		assert!(parse(&["--no-config", "--dashboard-database=only"]).is_err());
	}
}
