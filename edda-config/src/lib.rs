//! TOML settings mapped to the application's existing, validated CLI.
mod profile;

use anyhow::{Context, Result, bail, ensure};
use clap::{Arg, ArgAction, Parser};
use profile::Setting;
pub use profile::*;
use std::{
	ffi::OsString,
	io::Read,
	path::{Path, PathBuf},
};

pub fn parse<T: Parser>(application: &str) -> Result<T> {
	parse_or_exit(try_parse_from(application, std::env::args_os()))
}

pub fn parse_from<T: Parser>(
	application: &str,
	input: impl IntoIterator<Item = OsString>,
) -> Result<T> {
	parse_or_exit(try_parse_from(application, input))
}

pub fn parse_or_exit<T>(parsed: Result<T>) -> Result<T> {
	parsed.map_err(|error| match error.downcast::<clap::Error>() {
		Ok(clap) => clap.exit(),
		Err(other) => other,
	})
}

/// Resolve the same configuration while letting callers redact parser errors.
pub fn try_parse_from<T: Parser>(
	application: &str,
	input: impl IntoIterator<Item = OsString>,
) -> Result<T> {
	parse_settings(application, Path::new(""), input, None, |_| None)
}

pub struct SubcommandBindings<'a> {
	pub name: &'a str,
	pub bindings: &'a [Binding],
	/// An explicit flag that selects an alternative to the configured options.
	pub opt_out_flag: &'a str,
}

#[derive(Default)]
pub struct Bindings<'a> {
	pub root: &'a [Binding],
	pub subcommand: Option<SubcommandBindings<'a>>,
}

pub fn try_parse_profile<T: Parser>(application: &str, bindings: Bindings<'_>) -> Result<T> {
	try_parse_profile_from(
		application,
		Path::new(""),
		std::env::args_os(),
		bindings,
		|key| std::env::var_os(key),
	)
}

pub fn try_parse_profile_from<T: Parser>(
	application: &str,
	directory: &Path,
	input: impl IntoIterator<Item = OsString>,
	bindings: Bindings<'_>,
	env: impl Fn(&str) -> Option<OsString>,
) -> Result<T> {
	parse_settings(application, directory, input, Some(bindings), env)
}

pub fn help_requested(args: &[OsString]) -> bool {
	args.iter()
		.take_while(|arg| *arg != "--")
		.any(|arg| arg == "--help" || arg == "-h" || arg == "--version" || arg == "-V")
}

fn explicit_flag(args: &[OsString], flag: &str) -> bool {
	let long = format!("--{flag}");
	args.iter().take_while(|arg| *arg != "--").any(|arg| {
		arg.as_encoded_bytes()
			.strip_prefix(long.as_bytes())
			.is_some_and(|tail| tail.is_empty() || tail.starts_with(b"="))
	})
}

#[derive(Default)]
struct ConfigFiles {
	config: Option<PathBuf>,
	profile: Option<PathBuf>,
	no_config: bool,
}

impl ConfigFiles {
	fn extract(args: &mut Vec<OsString>, profile: bool) -> Result<Self> {
		let mut files = Self::default();
		let mut index = 0;
		while index < args.len() && args[index] != "--" {
			if args[index] == "--no-config" {
				files.no_config = true;
				args.remove(index);
				continue;
			}
			let Some((flag, path)) = [
				("--config", &mut files.config),
				("--profile", &mut files.profile),
			]
			.into_iter()
			.filter(|(flag, _)| profile || *flag == "--config")
			.find(|(flag, _)| explicit_flag(&args[index..=index], &flag[2..])) else {
				index += 1;
				continue;
			};
			ensure!(path.is_none(), "{flag} supplied twice");
			let option = args.remove(index);
			*path = Some(if option == flag {
				ensure!(
					index < args.len() && !args[index].as_encoded_bytes().starts_with(b"--"),
					"{flag} requires a path"
				);
				PathBuf::from(args.remove(index))
			} else {
				let value = option
					.to_str()
					.with_context(|| format!("use {flag} PATH for paths that are not UTF-8"))?;
				PathBuf::from(&value[flag.len() + 1..])
			});
		}
		ensure!(
			!files.no_config || files.config.is_none(),
			"--config conflicts with --no-config"
		);
		Ok(files)
	}

	fn read_config(&self, application: &str, directory: &Path) -> Result<(PathBuf, toml::Table)> {
		let local = directory.join("config.toml");
		let path = self
			.config
			.as_ref()
			.map(|path| directory.join(path))
			.unwrap_or_else(|| {
				if local.is_file() {
					local
				} else {
					directory.join(application).join("config.toml")
				}
			});
		let settings = if self.config.is_some() || (!self.no_config && path.exists()) {
			read_table(&path, "TOML configuration")?
		} else {
			toml::Table::new()
		};
		Ok((path, settings))
	}
}

fn read_table(path: &Path, label: &str) -> Result<toml::Table> {
	let mut bytes = Vec::new();
	std::fs::File::open(path)
		.with_context(|| format!("cannot open {label}"))?
		.take(65537)
		.read_to_end(&mut bytes)?;
	ensure!(bytes.len() <= 65536, "{label} exceeds 64 KiB");
	let source = std::str::from_utf8(&bytes).with_context(|| format!("{label} must be UTF-8"))?;
	// TOML diagnostics may include private values.
	toml::from_str(source).map_err(|_| anyhow::anyhow!("invalid {label}"))
}

fn config_args(
	key: &str,
	value: &toml::Value,
	argument: &Arg,
	path: &Path,
	output: &mut Vec<OsString>,
) -> Result<()> {
	let flag = argument
		.get_long()
		.expect("configuration uses long arguments");
	let values = match (argument.get_action(), value) {
		(ArgAction::SetTrue, toml::Value::Boolean(enabled)) => {
			Setting::Switch(*enabled).append(flag, output);
			return Ok(());
		}
		(_, toml::Value::String(v)) => vec![v.clone()],
		(_, toml::Value::Integer(v)) => vec![v.to_string()],
		(_, toml::Value::Array(v)) => v
			.iter()
			.map(|v| {
				v.as_str()
					.map(str::to_owned)
					.context("configuration arrays require strings")
			})
			.collect::<Result<_>>()?,
		_ => bail!("unsupported configuration value for {key}"),
	};
	ensure!(!values.is_empty(), "empty configuration array for {key}");
	let value = values.join(",");
	let value = if key.ends_with("_file") || key.ends_with("_dir") || key == "commander_sql_config"
	{
		path.parent()
			.unwrap_or(Path::new(""))
			.join(value)
			.into_os_string()
	} else {
		value.into()
	};
	Setting::Value(value).append(flag, output);
	Ok(())
}

fn parse_settings<T: Parser>(
	application: &str,
	directory: &Path,
	input: impl IntoIterator<Item = OsString>,
	profile: Option<Bindings<'_>>,
	env: impl Fn(&str) -> Option<OsString>,
) -> Result<T> {
	let mut args: Vec<_> = input.into_iter().collect();
	ensure!(!args.is_empty(), "missing executable name");
	let mut command = T::command()
		.arg(
			Arg::new("config")
				.long("config")
				.value_name("PATH")
				.global(profile.is_some())
				.help("Local TOML configuration file"),
		)
		.arg(
			Arg::new("no_config")
				.long("no-config")
				.global(profile.is_some())
				.action(ArgAction::SetTrue)
				.help(if profile.is_some() {
					"Disable automatic local config and profile loading"
				} else {
					"Disable automatic local config loading"
				}),
		);
	if profile.is_some() {
		command = command.arg(
			Arg::new("profile")
				.long("profile")
				.value_name("PATH")
				.global(true)
				.help("Shared Edda connection profile"),
		);
	}
	if help_requested(&args) {
		return T::from_arg_matches_mut(&mut command.try_get_matches_from(args)?)
			.map_err(Into::into);
	}
	let executable = args.remove(0);
	let files = ConfigFiles::extract(&mut args, profile.is_some())?;
	let sources = ConnectionSources::new(application, directory, &files, profile.is_some(), &env)?;
	let Bindings { root, subcommand } = profile.unwrap_or_default();
	let scoped = if let Some(scope) = subcommand {
		let selected = command
			.clone()
			.ignore_errors(true)
			.try_get_matches_from(std::iter::once(&executable).chain(&args))?;
		let active = selected.subcommand_name() == Some(scope.name)
			&& !explicit_flag(&args, scope.opt_out_flag);
		Some((
			scope.bindings,
			command
				.find_subcommand(scope.name)
				.expect("declared subcommand"),
			active,
		))
	} else {
		None
	};

	let mut merged = vec![executable];
	let mut tail = Vec::new();
	for (key, value) in &sources.config {
		let flag = key.replace('_', "-");
		ensure!(
			!matches!(
				flag.as_str(),
				"config" | "no-config" | "profile" | "help" | "version"
			),
			"reserved configuration key"
		);
		let (command, bindings, output) = match scoped {
			Some((bindings, subcommand, active))
				if bindings.iter().any(|binding| binding.flag == flag) =>
			{
				if !active {
					continue;
				}
				(subcommand, bindings, &mut tail)
			}
			_ => (&command, root, &mut merged),
		};
		let argument = command
			.get_arguments()
			.find(|arg| arg.get_long() == Some(&flag))
			.with_context(|| format!("unknown configuration key: {key}"))?;
		let env_wins = bindings.iter().any(|binding| {
			binding.flag == flag && ConnectionSources::environment(*binding, &env).is_some()
		});
		if !explicit_flag(&args, &flag) && !env_wins {
			config_args(key, value, argument, &sources.config_path, output)?;
		}
	}
	append_bindings(&sources, &args, root, &env, &mut merged);
	if let Some((bindings, _, true)) = scoped {
		append_bindings(&sources, &args, bindings, &env, &mut tail);
	}
	let end_of_options = args
		.iter()
		.position(|arg| arg == "--")
		.unwrap_or(args.len());
	args.splice(end_of_options..end_of_options, tail);
	merged.extend(args);
	T::from_arg_matches_mut(&mut command.try_get_matches_from_mut(merged)?).map_err(Into::into)
}

fn append_bindings(
	sources: &ConnectionSources,
	args: &[OsString],
	bindings: &[Binding],
	env: &impl Fn(&str) -> Option<OsString>,
	output: &mut Vec<OsString>,
) {
	for binding in bindings {
		if explicit_flag(args, binding.flag) {
			continue;
		}
		let configured = sources.has_config(binding.flag);
		let setting = ConnectionSources::environment(*binding, env)
			.map(Setting::Value)
			.or_else(|| (!configured).then(|| sources.profile(*binding)).flatten());
		if let Some(setting) = setting {
			setting.append(binding.flag, output);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[derive(Parser, Debug)]
	struct Settings {
		#[arg(long)]
		server: String,
		#[arg(long)]
		token_file: PathBuf,
		#[arg(long)]
		speak: bool,
		#[arg(long, default_value_t = 2)]
		poll_seconds: u64,
		#[arg(long, value_delimiter = ',')]
		events: Vec<String>,
	}
	#[test]
	fn legacy_parser_keeps_flat_config_without_loading_connection_profiles() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		std::fs::write(
			root.join("config.toml"),
			"server='flat-config'\ntoken_file='placeholder.token'",
		)
		.unwrap();
		std::fs::write(root.join("edda.toml"), "invalid profile").unwrap();
		let parsed: Settings = parse_settings("test", root, [OsString::from("test")], None, |_| {
			panic!("legacy parser must not read profile environment")
		})
		.unwrap();
		assert_eq!(parsed.server, "flat-config");
		assert_eq!(parsed.token_file, root.join("placeholder.token"));
	}

	#[test]
	fn config_paths_cli_precedence_lists_and_unknown_keys() {
		let root = std::env::temp_dir().join(format!(
			"edda-config-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap()
				.as_nanos()
		));
		std::fs::create_dir(&root).unwrap();
		let path = root.join("config.toml");
		std::fs::write(&path, "server = 'configured'\ntoken_file = 'private.token'\nspeak = true\npoll_seconds = 5\nevents = ['Scan', 'Docked']\n").unwrap();
		let input = |extra: &[&str]| {
			let mut v = vec![
				"test".into(),
				"--config".into(),
				path.as_os_str().to_owned(),
			];
			v.extend(extra.iter().map(OsString::from));
			v
		};
		let settings: Settings = parse_from(
			"unused",
			input(&["--server", "override", "--events", "Bounty"]),
		)
		.unwrap();
		assert_eq!(settings.server, "override");
		assert_eq!(settings.events, ["Bounty"]);
		assert_eq!(settings.token_file, root.join("private.token"));
		assert!(settings.speak);
		assert_eq!(settings.poll_seconds, 5);
		let settings: Settings = parse_from("unused", input(&["--token-file=cli.token"])).unwrap();
		assert_eq!(settings.token_file, PathBuf::from("cli.token"));
		assert_eq!(settings.events, ["Scan", "Docked"]);
		std::fs::write(&path, "unknown = 'private-value'").unwrap();
		let error = parse_from::<Settings>("unused", input(&[]))
			.unwrap_err()
			.to_string();
		assert!(error.contains("unknown configuration key"));
		assert!(!error.contains("private-value"));
		std::fs::write(&path, "server = 'secret-unterminated").unwrap();
		assert_eq!(
			parse_from::<Settings>("unused", input(&[]))
				.unwrap_err()
				.to_string(),
			"invalid TOML configuration"
		);
		assert!(
			parse_from::<Settings>("unused", input(&["--no-config"]))
				.unwrap_err()
				.to_string()
				.contains("conflicts")
		);
		let explicit: Settings = parse_from(
			root.to_str().unwrap(),
			[
				"test",
				"--no-config",
				"--server",
				"explicit",
				"--token-file",
				"explicit.token",
			]
			.into_iter()
			.map(OsString::from),
		)
		.unwrap();
		assert_eq!(explicit.server, "explicit");
		assert_eq!(explicit.token_file, PathBuf::from("explicit.token"));
		std::fs::remove_dir_all(root).unwrap();
	}
}
