use super::{ConfigFiles, explicit_flag, read_table};
use anyhow::{Result, ensure};
use std::{
	ffi::OsString,
	path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub struct Binding {
	section: &'static str,
	key: &'static str,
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

	pub const fn with_flag(mut self, flag: &'static str) -> Self {
		self.flag = flag;
		self
	}
}

pub const READER_SERVER: Binding = Binding::new("reader", "server", "server");
pub const READER_TOKEN: Binding =
	Binding::new("reader", "token_file", "token-file").with_env("EDDA_READER_TOKEN_FILE");
pub const READER_HTTP: Binding =
	Binding::new("reader", "allow_insecure_http", "allow-insecure-http").boolean();
pub const CATALOG_DATABASE: Binding =
	Binding::new("catalog", "database", "catalog-database").with_env("EDDA_CATALOG_DATABASE");
pub const CATALOG_USER: Binding =
	Binding::new("catalog", "user", "catalog-user").with_env("EDDA_CATALOG_USER");
pub const DEMAND_SERVER: Binding = Binding::new("demand", "server", "demand-server");
pub const DEMAND_TOKEN: Binding = Binding::new("demand", "token_file", "demand-token-file");
pub const DEMAND_NAMESPACE: Binding = Binding::new("demand", "namespace", "demand-namespace");
pub const DEMAND_HTTP: Binding = Binding::new(
	"demand",
	"allow_loopback_http",
	"allow-demand-loopback-http",
)
.boolean();
pub const MANAGEMENT_DATABASE: Binding =
	Binding::new("management", "database", "database").with_env("PGDATABASE");

const SCHEMA: &[Binding] = &[
	READER_SERVER,
	READER_TOKEN,
	READER_HTTP,
	CATALOG_DATABASE,
	CATALOG_USER,
	DEMAND_SERVER,
	DEMAND_TOKEN,
	DEMAND_NAMESPACE,
	DEMAND_HTTP,
	MANAGEMENT_DATABASE,
];

pub(super) struct Profile {
	path: PathBuf,
	settings: toml::Table,
}

impl Profile {
	pub(super) fn load(
		directory: &Path,
		files: &ConfigFiles,
		env: &impl Fn(&str) -> Option<OsString>,
	) -> Result<Self> {
		let explicit = files.profile.clone().or_else(|| {
			if files.no_config {
				None
			} else {
				env("EDDA_PROFILE").map(PathBuf::from)
			}
		});
		let path = directory.join(explicit.as_deref().unwrap_or(Path::new("edda.toml")));
		let settings = if explicit.is_some() || (!files.no_config && path.try_exists()?) {
			read_table(&path, "connection profile")?
		} else {
			toml::Table::new()
		};
		for (section, value) in &settings {
			ensure!(
				SCHEMA.iter().any(|field| field.section == section),
				"unknown connection profile section"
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

/// Loaded sources shared by the parsers and the launcher. Only bindings named
/// by the caller can supply profile or environment values.
pub struct ConnectionSources {
	pub(super) config: toml::Table,
	pub(super) config_path: PathBuf,
	profile: Option<Profile>,
}

impl ConnectionSources {
	pub(super) fn new(
		application: &str,
		directory: &Path,
		files: &ConfigFiles,
		profile: bool,
		env: &impl Fn(&str) -> Option<OsString>,
	) -> Result<Self> {
		let (config_path, config) = files.read_config(application, directory)?;
		let profile = profile
			.then(|| Profile::load(directory, files, env))
			.transpose()?;
		Ok(Self {
			config,
			config_path,
			profile,
		})
	}

	pub(super) fn environment(
		binding: Binding,
		env: &impl Fn(&str) -> Option<OsString>,
	) -> Option<OsString> {
		binding.environment.and_then(env)
	}

	pub(super) fn profile(&self, binding: Binding) -> Option<Setting> {
		self.profile.as_ref()?.value(binding)
	}

	/// Inspect the same configuration files as the child, without parsing or
	/// consuming the arguments that will be forwarded to it.
	pub fn for_launch(
		application: &str,
		directory: &Path,
		args: &[OsString],
		env: &impl Fn(&str) -> Option<OsString>,
	) -> Result<Self> {
		let mut options = args.to_vec();
		let files = ConfigFiles::extract(&mut options, true)?;
		Self::new(application, directory, &files, true, env)
	}

	pub fn has_override(&self, args: &[OsString], binding: Binding) -> bool {
		explicit_flag(args, binding.flag)
			|| self.has_config(binding.flag)
			|| self.profile(binding).is_some()
	}

	/// Supply a missing development default, or forward an existing environment
	/// override for compatibility with clients built before profile support.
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
		self.config.keys().any(|key| key.replace('_', "-") == flag)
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
	fn reader_and_demand_precedence_respects_false_and_uses_only_existing_env() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		let defaults = parse(root, &[], &[]).unwrap();
		assert_eq!(defaults.token_file, Path::new("default.token"));
		assert_eq!(defaults.demand_namespace, "default-namespace");

		fs::write(root.join("edda.toml"), "[reader]\ntoken_file='profile.token'\nallow_insecure_http=true\n[demand]\nnamespace='profile-namespace'").unwrap();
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
			("EDDA_READER_TOKEN_FILE", "env.token"),
			("EDDA_DEMAND_NAMESPACE", "unused"),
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
		let env = [("EDDA_PROFILE", "profiles/env.toml")];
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
			(&[][..], &[("EDDA_PROFILE", "missing.toml")][..]),
		] {
			assert_eq!(
				parse(root, args, env).unwrap_err().to_string(),
				"cannot open connection profile"
			);
		}

		fs::write(root.join("edda.toml"), "invalid profile").unwrap();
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
				"unknown connection profile section",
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
				"invalid connection profile",
			),
		] {
			fs::write(directory.path().join("edda.toml"), source).unwrap();
			assert_eq!(
				parse(directory.path(), &[], &[]).unwrap_err().to_string(),
				message
			);
		}
	}
}
