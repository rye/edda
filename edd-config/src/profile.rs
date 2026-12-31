use super::{ConfigFiles, discover_shared, explicit_flag, read_table};
use anyhow::{Result, ensure};
use std::{
	ffi::OsString,
	path::{Path, PathBuf},
};

/// A connection setting: a key in a connection table, and the option that it is for.
///
/// Several programs need the same connection, for example to the Eddington API. With a
/// binding, it is configured once, as [the crate documentation](crate#the-shared-file)
/// shows. The constants of this crate are all the bindings there are. A program passes
/// those that it uses in its [`Bindings`](crate::Bindings).
///
/// Some also have an environment variable, which wins over the file. The descriptions of
/// the constants name it, together with the default name of the option.
#[derive(Debug, Clone, Copy)]
pub struct Binding {
	section: &'static str,
	key: &'static str,
	/// The name of the option in the program, without its dashes.
	pub flag: &'static str,
	environment: Option<&'static str>,
	boolean: bool,
}

impl Binding {
	const fn new(section: &'static str, key: &'static str, flag: &'static str) -> Self {
		Self {
			section,
			key,
			flag,
			environment: None,
			boolean: false,
		}
	}

	const fn with_env(mut self, environment: &'static str) -> Self {
		self.environment = Some(environment);
		self
	}

	const fn boolean(mut self) -> Self {
		self.boolean = true;
		self
	}

	/// The same setting, for a program whose option has another name.
	///
	/// `flag` is that name without its dashes.
	///
	/// ```
	/// use edd_config::READER_SERVER;
	///
	/// // The setting `server` in `[reader]` is now for the option `--upstream`.
	/// let binding = READER_SERVER.with_flag("upstream");
	/// assert_eq!(binding.flag, "upstream");
	/// ```
	#[must_use]
	pub const fn with_flag(mut self, flag: &'static str) -> Self {
		self.flag = flag;
		self
	}
}

/// `server` in `[reader]`: the address of the Eddington API, such as
/// `http://127.0.0.1:8733`. For `--server`.
pub const READER_SERVER: Binding = Binding::new("reader", "server", "server");
/// `token_file` in `[reader]`: the file with the token for reading from the API. For
/// `--token-file`, or the variable `EDDINGTON_READER_TOKEN_FILE`.
///
/// A relative path in the table starts at the folder of the configuration file.
pub const READER_TOKEN: Binding =
	Binding::new("reader", "token_file", "token-file").with_env("EDDINGTON_READER_TOKEN_FILE");
/// `allow_insecure_http` in `[reader]`: `true` to use an API address without HTTPS. For
/// `--allow-insecure-http`.
pub const READER_HTTP: Binding =
	Binding::new("reader", "allow_insecure_http", "allow-insecure-http").boolean();
/// `commander` in `[reader]`: the ID of the commander that a client asks about when nothing
/// else names one. For `--commander`.
pub const READER_COMMANDER: Binding = Binding::new("reader", "commander", "commander");
/// `database` in `[catalog]`: the PostgreSQL database of the material catalog. For
/// `--catalog-database`, or the variable `EDDINGTON_CATALOG_DATABASE`.
///
/// There is no setting for the host, the port or the password. The programs take them from
/// the usual variables of PostgreSQL, such as `PGHOST`, and from its password file.
pub const CATALOG_DATABASE: Binding =
	Binding::new("catalog", "database", "catalog-database").with_env("EDDINGTON_CATALOG_DATABASE");
/// `user` in `[catalog]`: the PostgreSQL login for reading the material catalog. For
/// `--catalog-user`, or the variable `EDDINGTON_CATALOG_USER`.
pub const CATALOG_USER: Binding =
	Binding::new("catalog", "user", "catalog-user").with_env("EDDINGTON_CATALOG_USER");
/// `server` in `[demand]`: the address of the cache controller, which is asked for more
/// detail in the material catalog. For `--demand-server`.
pub const DEMAND_SERVER: Binding = Binding::new("demand", "server", "demand-server");
/// `token_file` in `[demand]`: the file with the token for the cache controller. For
/// `--demand-token-file`.
///
/// A relative path starts at the folder of the configuration file.
pub const DEMAND_TOKEN: Binding = Binding::new("demand", "token_file", "demand-token-file");
/// `namespace` in `[demand]`: a name that becomes part of the keys by which the cache
/// controller recognizes a repeated request. For `--demand-namespace`.
pub const DEMAND_NAMESPACE: Binding = Binding::new("demand", "namespace", "demand-namespace");
/// `allow_loopback_http` in `[demand]`: `true` to use a cache controller on the same computer
/// without HTTPS. For `--allow-demand-loopback-http`.
pub const DEMAND_HTTP: Binding = Binding::new(
	"demand",
	"allow_loopback_http",
	"allow-demand-loopback-http",
)
.boolean();
/// `database` in `[management]`: the PostgreSQL database that the operator commands work
/// on. For `--database`, or the variable `PGDATABASE`.
///
/// Host, port, user and password come from PostgreSQL's own variables and password file, as
/// for [`CATALOG_DATABASE`].
pub const MANAGEMENT_DATABASE: Binding =
	Binding::new("management", "database", "database").with_env("PGDATABASE");

const SCHEMA: &[Binding] = &[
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
	MANAGEMENT_DATABASE,
];

pub(super) const APPLICATIONS: &[&str] = &[
	"edd-ingest-api",
	"edd-galaxy-sync",
	"edd-mcp-server",
	"edd-events-client",
	"edd-collector",
	"edd-catalog-cli",
	"edd-ui",
];

/// No program reads this section any more, but configuration files may have it.
const FORMER_SECTION: &str = "galaxy-maintenance";

pub(super) struct Profile {
	path: PathBuf,
	settings: toml::Table,
}

impl Profile {
	pub(super) fn read(path: PathBuf) -> Result<Self> {
		let settings = read_table(&path, "connection profile")?;
		Self::new(path, settings)
	}

	fn new(path: PathBuf, mut settings: toml::Table) -> Result<Self> {
		for &app in APPLICATIONS {
			let legacy = app.replacen("edd-", "edda-", 1);
			if let Some(table) = settings.remove(&legacy) {
				eprintln!("warning: [{legacy}] is deprecated, use [{app}]");
				settings.entry(app).or_insert(table);
			}
		}
		for (section, value) in &settings {
			if APPLICATIONS.contains(&section.as_str())
				|| matches!(
					section.as_str(),
					FORMER_SECTION | "roles" | "databases" | "peers"
				) {
				ensure!(
					value.is_table(),
					"application configuration sections must be tables"
				);
				continue;
			}
			ensure!(
				SCHEMA.iter().any(|field| field.section == section),
				"unknown connection profile section or application table"
			);
			let table = value
				.as_table()
				.ok_or_else(|| anyhow::anyhow!("connection profile sections must be tables"))?;
			for (key, value) in table {
				let field = SCHEMA
					.iter()
					.find(|field| field.section == section && field.key == key)
					.ok_or_else(|| anyhow::anyhow!("unknown connection profile key"))?;
				ensure!(
					if field.boolean {
						value.is_bool()
					} else {
						value.is_str()
					},
					"invalid connection profile value type"
				);
			}
		}
		Ok(Self { path, settings })
	}

	pub(super) fn take_application(&mut self, application: &str) -> Option<(PathBuf, toml::Table)> {
		let toml::Value::Table(table) = self.settings.remove(application)? else {
			unreachable!("application sections were validated as tables");
		};
		Some((self.path.clone(), table))
	}

	fn value(&self, binding: Binding) -> Option<Setting> {
		let value = self.settings.get(binding.section)?.get(binding.key)?;
		if let Some(enabled) = value.as_bool() {
			return Some(Setting::Switch(enabled));
		}
		let text = value.as_str()?;
		let value = if binding.key == "token_file" {
			self.path.parent()?.join(text).into_os_string()
		} else {
			text.into()
		};
		Some(Setting::Value(value))
	}
}

pub(super) enum Setting {
	Value(OsString),
	Switch(bool),
}

impl Setting {
	pub(super) fn append(self, flag: &str, args: &mut Vec<OsString>) {
		match self {
			Self::Value(value) => {
				let mut option = OsString::from(format!("--{flag}="));
				option.push(value);
				args.push(option);
			}
			Self::Switch(true) => args.push(format!("--{flag}").into()),
			Self::Switch(false) => {}
		}
	}
}

/// What the configuration files say, for a program that starts another one.
///
/// The parser functions of this crate return finished options. A launcher needs something
/// else: it adds defaults of its own, such as a local address, but only for settings that
/// the user has not made. This tells it which those are.
///
/// Create it with [`for_launch`](Self::for_launch), ask
/// [`launch_value`](Self::launch_value) for each [`Binding`], and then start the program
/// with its arguments and the values that this returned. The program reads the files again
/// itself.
///
/// `{:?}` prints the path of the program's own settings, but none of them.
pub struct ConnectionSources {
	pub(super) config: toml::Table,
	pub(super) config_path: PathBuf,
	profile: Option<Profile>,
	/// The other application tables in the shared file that was used, if any.
	applications: toml::Table,
}

impl std::fmt::Debug for ConnectionSources {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("ConnectionSources")
			.field("config_path", &self.config_path)
			.finish_non_exhaustive()
	}
}

impl ConnectionSources {
	pub(super) fn new(
		application: &str,
		directory: &Path,
		files: &ConfigFiles,
		profile: bool,
		env: &impl Fn(&str) -> Option<OsString>,
	) -> Result<Self> {
		let mut config = None;
		let mut shared = None;
		if let Some(path) = files.selected_config(directory, env) {
			let settings = read_table(&path, "TOML configuration")?;
			if settings.values().any(toml::Value::is_table) {
				// Without this app's table, fall back to the legacy files, as
				// discovery does, so apps can migrate one at a time.
				let mut document = Profile::new(path, settings)?;
				config = document.take_application(application);
				shared = Some(document);
			} else {
				config = Some((path, settings));
			}
		}
		let profile_path = if profile {
			files.profile.clone().or_else(|| {
				(!files.no_config)
					.then(|| super::lookup("EDDINGTON_PROFILE", env).map(PathBuf::from))
					.flatten()
			})
		} else {
			None
		};
		// A legacy flat config can still use shared connection defaults, as
		// before. A selected shared file supplies both kinds of settings.
		if !files.no_config
			&& shared.is_none()
			&& (config.is_none() || (profile && profile_path.is_none()))
			&& let Some(path) = discover_shared(directory)?
		{
			let mut document = Profile::read(path)?;
			if config.is_none() {
				config = document.take_application(application);
			}
			shared = Some(document);
		}
		let (config_path, config) = match config {
			Some(config) => config,
			None => files.read_legacy(application, directory)?,
		};
		let applications = shared
			.as_ref()
			.map_or_default(|document| document.settings.clone());
		let profile = match profile_path {
			Some(path) => Some(Profile::read(directory.join(path))?),
			None if profile => shared,
			None => None,
		};
		Ok(Self {
			config,
			config_path,
			profile,
			applications,
		})
	}

	pub(super) fn environment(
		binding: Binding,
		env: &impl Fn(&str) -> Option<OsString>,
	) -> Option<OsString> {
		binding.environment.and_then(|key| super::lookup(key, env))
	}

	pub(super) fn profile(&self, binding: Binding) -> Option<Setting> {
		self.profile.as_ref()?.value(binding)
	}

	/// Reads the configuration files that a program will use with these arguments.
	///
	/// - `application` is the program, as for [`parse`](crate::parse).
	/// - `directory` is the folder that it will be started in.
	/// - `args` are its arguments, without its name. `--config`, `--no-config` and
	///   `--profile` select the files. The others are ignored, and none is checked.
	/// - `env` looks up an environment variable, usually with [`std::env::var_os`].
	///
	/// It changes nothing. A file at a place that is no longer used is read there, and the
	/// program itself moves it later.
	///
	/// # Errors
	/// Returns an error if one of these three options lacks its path, is given twice, or
	/// contradicts another, or if a file is missing or invalid. Keys in the program's own
	/// table are not checked.
	pub fn for_launch(
		application: &str,
		directory: &Path,
		args: &[OsString],
		env: &impl Fn(&str) -> Option<OsString>,
	) -> Result<Self> {
		let mut options = args.to_vec();
		let mut files = ConfigFiles::extract(&mut options, true)?;
		files.inspect_only = true;
		Self::new(application, directory, &files, true, env)
	}

	/// The value of an option in the program's own settings, as it is in the file.
	///
	/// `flag` is the name of the option without its dashes. The command line, the
	/// environment and the connection tables are not looked at. `None` means that the
	/// settings do not have it.
	#[must_use]
	pub fn config_value(&self, flag: &str) -> Option<&toml::Value> {
		self.config
			.iter()
			.find(|(key, _)| key.replace('_', "-") == flag)
			.map(|(_, value)| value)
	}

	/// The table of another application in the same shared file, as it is in the file.
	///
	/// Returns `None` if no shared file was used or it has no such table. The program's own
	/// table is not found this way: use [`config_value`](Self::config_value).
	#[must_use]
	pub fn application_table(&self, application: &str) -> Option<&toml::Table> {
		self.applications.get(application)?.as_table()
	}

	/// Whether the arguments or a configuration file set the option of a binding.
	///
	/// `args` are the arguments of the program without its name. An environment variable
	/// does not count here. A setting `false` in a file counts.
	#[must_use]
	pub fn has_override(&self, args: &[OsString], binding: Binding) -> bool {
		explicit_flag(args, binding.flag)
			|| self.has_config(binding.flag)
			|| self.profile(binding).is_some()
	}

	/// The value that the launcher has to add for the option of a binding.
	///
	/// - `None` if the option is among `args`, or a configuration file sets it and no
	///   environment variable does. The program then finds the value itself.
	/// - The value of the binding's environment variable, if that is set. The program would
	///   use the same value without it.
	/// - Otherwise `default`.
	///
	/// `args` are the arguments of the program without its name. `env` looks up a variable,
	/// as for [`for_launch`](Self::for_launch).
	#[must_use]
	pub fn launch_value(
		&self,
		args: &[OsString],
		binding: Binding,
		env: &impl Fn(&str) -> Option<OsString>,
		default: &str,
	) -> Option<OsString> {
		if explicit_flag(args, binding.flag) {
			return None;
		}
		Self::environment(binding, env).or_else(|| {
			(!self.has_config(binding.flag) && self.profile(binding).is_none())
				.then(|| default.into())
		})
	}

	pub(super) fn has_config(&self, flag: &str) -> bool {
		self.config_value(flag).is_some()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Bindings, try_parse_profile_from};
	use clap::Parser;
	use std::fs;

	#[derive(Debug, Parser)]
	struct Options {
		#[arg(long, default_value = "default.token")]
		token_file: PathBuf,
		#[arg(long, default_value = "default-namespace")]
		demand_namespace: String,
		#[arg(long)]
		allow_insecure_http: bool,
	}

	fn parse(directory: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<Options> {
		try_parse_profile_from(
			"test",
			directory,
			std::iter::once("test")
				.chain(args.iter().copied())
				.map(OsString::from),
			Bindings {
				root: &[READER_TOKEN, READER_HTTP, DEMAND_NAMESPACE],
				subcommand: None,
			},
			|key| {
				env.iter()
					.find(|(name, _)| *name == key)
					.map(|(_, value)| (*value).into())
			},
		)
	}

	#[test]
	fn transition_precedence_and_state() {
		let dir = tempfile::tempdir().unwrap();
		let root = dir.path();
		fs::write(
			root.join("edda.toml"),
			"[reader]\ntoken_file='file'\n[edda-ingest-api]\ncollector_id='old'",
		)
		.unwrap();
		let aliases = [
			("EDDINGTON_READER_TOKEN_FILE", "long"),
			("EDD_READER_TOKEN_FILE", "short"),
			("EDDA_READER_TOKEN_FILE", "old"),
		];
		for (i, (_, expected)) in aliases.iter().enumerate() {
			assert_eq!(
				parse(root, &[], &aliases[i..]).unwrap().token_file,
				Path::new(expected)
			);
		}
		assert_eq!(parse(root, &[], &[]).unwrap().token_file, root.join("file"));
		fs::create_dir(root.join(".edda")).unwrap();
		assert_eq!(crate::state_root(root), ".edda");
		fs::create_dir(root.join(".eddington")).unwrap();
		assert_eq!(crate::state_root(root), ".eddington");
		fs::write(root.join("eddington.toml"), "[reader]\ntoken_file='new'").unwrap();
		assert_eq!(parse(root, &[], &[]).unwrap().token_file, root.join("new"));
	}

	#[test]
	fn reader_and_demand_precedence_respects_false_and_uses_only_existing_env() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		let defaults = parse(root, &[], &[]).unwrap();
		assert_eq!(defaults.token_file, Path::new("default.token"));
		assert_eq!(defaults.demand_namespace, "default-namespace");

		fs::write(root.join("eddington.toml"), "[reader]\ntoken_file='profile.token'\nallow_insecure_http=true\n[demand]\nnamespace='profile-namespace'").unwrap();
		let profile = parse(root, &[], &[]).unwrap();
		assert_eq!(profile.token_file, root.join("profile.token"));
		assert_eq!(profile.demand_namespace, "profile-namespace");
		assert!(profile.allow_insecure_http);

		fs::write(
			root.join("config.toml"),
			"token_file='config.token'\ndemand_namespace='config-namespace'\nallow_insecure_http=false",
		)
		.unwrap();
		let config = parse(root, &[], &[]).unwrap();
		assert_eq!(config.token_file, root.join("config.token"));
		assert_eq!(config.demand_namespace, "config-namespace");
		assert!(!config.allow_insecure_http);

		let env = [
			("EDDINGTON_READER_TOKEN_FILE", "env.token"),
			("EDDINGTON_DEMAND_NAMESPACE", "unused"),
		];
		let environment = parse(root, &[], &env).unwrap();
		assert_eq!(environment.token_file, Path::new("env.token"));
		assert_eq!(environment.demand_namespace, "config-namespace");

		let explicit = parse(
			root,
			&[
				"--token-file",
				"cli.token",
				"--demand-namespace=cli-namespace",
				"--allow-insecure-http",
			],
			&env,
		)
		.unwrap();
		assert_eq!(explicit.token_file, Path::new("cli.token"));
		assert_eq!(explicit.demand_namespace, "cli-namespace");
		assert!(explicit.allow_insecure_http);
	}

	#[test]
	fn profile_selection_requires_selected_files_and_resolves_relative_paths() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		fs::create_dir(root.join("profiles")).unwrap();
		fs::write(
			root.join("profiles/env.toml"),
			"[reader]\ntoken_file='env-profile.token'",
		)
		.unwrap();
		fs::write(
			root.join("profiles/cli.toml"),
			"[reader]\ntoken_file='cli-profile.token'",
		)
		.unwrap();
		let env = [("EDDINGTON_PROFILE", "profiles/env.toml")];
		assert_eq!(
			parse(root, &[], &env).unwrap().token_file,
			root.join("profiles/env-profile.token")
		);
		assert_eq!(
			parse(root, &["--profile=profiles/cli.toml"], &env)
				.unwrap()
				.token_file,
			root.join("profiles/cli-profile.token")
		);

		for (args, env) in [
			(&["--profile", "missing.toml"][..], &env[..]),
			(&[][..], &[("EDDINGTON_PROFILE", "missing.toml")][..]),
		] {
			assert_eq!(
				parse(root, args, env).unwrap_err().to_string(),
				"cannot open connection profile"
			);
		}

		fs::write(root.join("eddington.toml"), "invalid profile").unwrap();
		assert_eq!(
			parse(root, &["--no-config"], &env).unwrap().token_file,
			Path::new("default.token")
		);
		assert_eq!(
			parse(
				root,
				&["--no-config", "--profile", "profiles/cli.toml"],
				&env
			)
			.unwrap()
			.token_file,
			root.join("profiles/cli-profile.token")
		);
	}

	#[test]
	fn strict_profile_errors_never_echo_unknown_fields_or_values() {
		let directory = tempfile::tempdir().unwrap();
		for (source, message) in [
			(
				"[writer]\ntoken='placeholder-value'",
				"unknown connection profile section or application table",
			),
			(
				"[reader]\nunknown='placeholder-value'",
				"unknown connection profile key",
			),
			(
				"[reader]\nallow_insecure_http='placeholder-value'",
				"invalid connection profile value type",
			),
			(
				"[reader]\ntoken_file='placeholder-value",
				"invalid connection profile at line 2",
			),
		] {
			fs::write(directory.path().join("eddington.toml"), source).unwrap();
			assert_eq!(
				parse(directory.path(), &[], &[]).unwrap_err().to_string(),
				message
			);
		}
	}
}
