//! TOML settings mapped to the application's existing, validated CLI.
mod legacy;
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

/// # Errors
///
/// Returns an error if the input is unsupported or cannot be decoded.
pub fn parse<T: Parser>(application: &str) -> Result<T> {
	parse_or_exit(try_parse_from(application, std::env::args_os()))
}

/// # Errors
///
/// Returns an error if command-line or TOML configuration is invalid, or the configuration
/// file cannot be read.
pub fn parse_from<T: Parser>(
	application: &str,
	input: impl IntoIterator<Item = OsString>,
) -> Result<T> {
	parse_or_exit(try_parse_from(application, input))
}

/// # Errors
/// Returns errors other than command-line parser errors, which exit the process.
pub fn parse_or_exit<T>(parsed: Result<T>) -> Result<T> {
	parsed.map_err(|error| match error.downcast::<clap::Error>() {
		Ok(clap) => clap.exit(),
		Err(other) => other,
	})
}

/// Resolve the same configuration while letting callers redact parser errors.
///
/// # Errors
///
/// Returns an error if command-line or TOML configuration is invalid, or the configuration
/// file cannot be read.
pub fn try_parse_from<T: Parser>(
	application: &str,
	input: impl IntoIterator<Item = OsString>,
) -> Result<T> {
	parse_settings(application, Path::new(""), input, None, &mut [], |key| {
		std::env::var_os(key)
	})
}

/// Parse an application's CLI and one explicitly recognized nested TOML table.
///
/// # Errors
/// Returns an error if the command line or configuration is invalid.
pub fn try_parse_with_table_from<T: Parser, C: serde::de::DeserializeOwned>(
	application: &str,
	table: &str,
	input: impl IntoIterator<Item = OsString>,
) -> Result<(T, Option<(C, PathBuf)>)> {
	let mut nested = None;
	let args = parse_settings(
		application,
		Path::new(""),
		input,
		None,
		&mut [(table, &mut nested)],
		|key| std::env::var_os(key),
	)?;
	Ok((args, decode_table(table, nested)?))
}

/// Two decoded application tables and their configuration directories.
pub type ApplicationTables<A, B> = (Option<(A, PathBuf)>, Option<(B, PathBuf)>);

/// Read two optional application tables from the same configuration as the CLI.
///
/// # Errors
/// Returns an error if the command line or configuration is invalid.
pub fn try_parse_with_tables_from<T, A, B>(
	application: &str,
	(first, second): (&str, &str),
	input: impl IntoIterator<Item = OsString>,
) -> Result<(T, ApplicationTables<A, B>)>
where
	T: Parser,
	A: serde::de::DeserializeOwned,
	B: serde::de::DeserializeOwned,
{
	let (mut a, mut b) = (None, None);
	let args = parse_settings(
		application,
		Path::new(""),
		input,
		None,
		&mut [(first, &mut a), (second, &mut b)],
		|key| std::env::var_os(key),
	)?;
	Ok((args, (decode_table(first, a)?, decode_table(second, b)?)))
}

/// Read a shared application table for a host whose existing CLI is parsed separately.
///
/// # Errors
/// Returns an error if the shared file or selected table cannot be read or decoded.
pub fn shared_application_table<C: serde::de::DeserializeOwned>(
	application: &str,
	table: &str,
	config: Option<&Path>,
) -> Result<Option<(C, PathBuf)>> {
	let path = match config
		.map(Path::to_owned)
		.or_else(|| std::env::var_os("EDDA_CONFIG").map(PathBuf::from))
	{
		Some(path) => Some(path),
		None => discover_shared(Path::new("."))?,
	};
	let Some(path) = path else {
		return Ok(None);
	};
	let mut document = profile::Profile::read(path)?;
	let Some((path, mut settings)) = document.take_application(application) else {
		return Ok(None);
	};
	let nested = settings.remove(table);
	ensure!(
		settings.is_empty(),
		"unknown configuration key in {application}"
	);
	decode_table(table, nested.map(|value| (value, path)))
}

fn decode_table<C: serde::de::DeserializeOwned>(
	table: &str,
	nested: Option<(toml::Value, PathBuf)>,
) -> Result<Option<(C, PathBuf)>> {
	nested
		.map(|(value, path)| {
			ensure!(value.is_table(), "{table} configuration must be a table");
			let decoded = value
				.try_into()
				.map_err(|_| anyhow::anyhow!("invalid {table} configuration"))?;
			Ok((decoded, path.parent().unwrap_or(Path::new("")).to_owned()))
		})
		.transpose()
}

type NestedTable<'a> = (&'a str, &'a mut Option<(toml::Value, PathBuf)>);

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

/// # Errors
/// Returns an error for invalid command-line arguments, configuration, or profile settings.
pub fn try_parse_profile<T: Parser>(application: &str, bindings: Bindings<'_>) -> Result<T> {
	try_parse_profile_from(
		application,
		Path::new(""),
		std::env::args_os(),
		bindings,
		|key| std::env::var_os(key),
	)
}

/// # Errors
/// Returns an error for invalid arguments, configuration, or profile settings.
pub fn try_parse_profile_from<T: Parser>(
	application: &str,
	directory: &Path,
	input: impl IntoIterator<Item = OsString>,
	bindings: Bindings<'_>,
	env: impl Fn(&str) -> Option<OsString>,
) -> Result<T> {
	parse_settings(application, directory, input, Some(bindings), &mut [], env)
}

#[must_use]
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
	inspect_only: bool,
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

	fn selected_config(
		&self,
		directory: &Path,
		env: &impl Fn(&str) -> Option<OsString>,
	) -> Option<PathBuf> {
		if self.no_config {
			return None;
		}
		self.config
			.clone()
			.or_else(|| env("EDDA_CONFIG").map(PathBuf::from))
			.map(|path| directory.join(path))
	}

	fn read_legacy(&self, application: &str, directory: &Path) -> Result<(PathBuf, toml::Table)> {
		let local = directory.join("config.toml");
		if self.no_config {
			return Ok((
				directory.join(application).join("config.toml"),
				toml::Table::new(),
			));
		}
		if local.is_file() {
			let settings = read_table(&local, "TOML configuration")?;
			return Ok((local, settings));
		}
		let mut stderr = std::io::stderr();
		let messages = (!self.inspect_only).then_some(&mut stderr as &mut dyn std::io::Write);
		legacy::read_app_config(application, directory, messages)
	}
}

fn discover_shared(directory: &Path) -> Result<Option<PathBuf>> {
	let directory = std::path::absolute(if directory.as_os_str().is_empty() {
		Path::new(".")
	} else {
		directory
	})?;
	for ancestor in directory.ancestors() {
		let path = ancestor.join("edda.toml");
		if path.try_exists()? {
			return Ok(Some(path));
		}
	}
	Ok(None)
}

const CONFIG_SIZE_LIMIT: usize = 64 * 1024;

fn read_config_text(path: &Path, label: &str) -> Result<String> {
	let mut bytes = Vec::new();
	std::fs::File::open(path)
		.with_context(|| format!("cannot open {label}"))?
		.take(CONFIG_SIZE_LIMIT as u64 + 1)
		.read_to_end(&mut bytes)?;
	ensure!(bytes.len() <= CONFIG_SIZE_LIMIT, "{label} exceeds 64 KiB");
	String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{label} must be UTF-8"))
}

fn parse_config_table(source: &str, label: &str) -> Result<toml::Table> {
	// TOML diagnostics may include private values.
	toml::from_str(source).map_err(|_| anyhow::anyhow!("invalid {label}"))
}

fn read_table(path: &Path, label: &str) -> Result<toml::Table> {
	parse_config_table(&read_config_text(path, label)?, label)
}

fn is_config_path_flag(flag: &str) -> bool {
	flag.ends_with("-file") || flag.ends_with("-dir") || flag == "commander-sql-config"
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
	let value = if is_config_path_flag(flag) {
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

fn config_command<T: Parser>(profile: bool) -> clap::Command {
	let mut command = T::command()
		.arg(
			Arg::new("config")
				.long("config")
				.value_name("PATH")
				.global(profile)
				.help("Shared or per-application TOML file (overrides EDDA_CONFIG)"),
		)
		.arg(
			Arg::new("no_config")
				.long("no-config")
				.global(profile)
				.action(ArgAction::SetTrue)
				.help(if profile {
					"Disable automatic local config and profile loading"
				} else {
					"Disable automatic local config loading"
				}),
		);
	if profile {
		command = command.arg(
			Arg::new("profile")
				.long("profile")
				.value_name("PATH")
				.global(true)
				.help("Shared Edda connection profile"),
		);
	}
	command
}

fn parse_settings<T: Parser>(
	application: &str,
	directory: &Path,
	input: impl IntoIterator<Item = OsString>,
	profile: Option<Bindings<'_>>,
	nested: &mut [NestedTable<'_>],
	env: impl Fn(&str) -> Option<OsString>,
) -> Result<T> {
	let mut args: Vec<_> = input.into_iter().collect();
	ensure!(!args.is_empty(), "missing executable name");
	let mut command = config_command::<T>(profile.is_some());
	if help_requested(&args) {
		return T::from_arg_matches_mut(&mut command.try_get_matches_from(args)?)
			.map_err(Into::into);
	}
	let executable = args.remove(0);
	let files = ConfigFiles::extract(&mut args, profile.is_some())?;
	let mut sources =
		ConnectionSources::new(application, directory, &files, profile.is_some(), &env)?;
	for (table, output) in nested {
		**output = sources
			.config
			.remove(*table)
			.map(|value| (value, sources.config_path.clone()));
	}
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

const GALAXY_MAINTENANCE_SECTION: &str = "galaxy-maintenance";

/// Dump splitting policy for one Spansh publication tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GalaxyShardPolicy {
	pub systems: Option<std::num::NonZeroU64>,
	pub index_systems: bool,
	pub zstd_level: i32,
}

/// Load the configured dump splitting policy for a Spansh tier.
///
/// # Errors
/// Returns an error if the configuration cannot be read, the tier is unknown,
/// or the policy settings are invalid.
pub fn galaxy_shard_policy(directory: &Path, tier: &str) -> Result<GalaxyShardPolicy> {
	let path = std::env::var_os("EDDA_CONFIG").map(PathBuf::from);
	let path = match path {
		Some(path) => Some(directory.join(path)),
		None => discover_shared(directory)?,
	};
	let config = path
		.map(|path| read_table(&path, "edda.toml"))
		.transpose()?;
	shard_policy(config.as_ref(), tier)
}

fn shard_policy(config: Option<&toml::Table>, tier: &str) -> Result<GalaxyShardPolicy> {
	let default = match tier {
		"full" => Some(1_000_000),
		"1month" => Some(10_000),
		"7days" | "1day" => None,
		_ => bail!("unknown Spansh tier {tier}"),
	};
	let table = config
		.and_then(|config| config.get(GALAXY_MAINTENANCE_SECTION))
		.and_then(|maintenance| maintenance.get("tiers"))
		.and_then(|tiers| tiers.get(tier));
	let systems = match table.and_then(|tier| tier.get("shard_systems")) {
		None => default.and_then(std::num::NonZeroU64::new),
		Some(value) if value.as_str() == Some("whole") => None,
		Some(value) => Some(
			value
				.as_integer()
				.and_then(|n| u64::try_from(n).ok())
				.and_then(std::num::NonZeroU64::new)
				.context("shard_systems must be a positive integer or whole")?,
		),
	};
	let index_systems = table
		.and_then(|tier| tier.get("index_systems"))
		.map(|value| value.as_bool().context("index_systems must be a boolean"))
		.transpose()?
		.unwrap_or(tier != "full");
	let zstd_level = table
		.and_then(|tier| tier.get("zstd_level"))
		.map(|value| {
			value
				.as_integer()
				.filter(|level| (1..=22).contains(level))
				.context("zstd_level must be an integer between 1 and 22")
		})
		.transpose()?
		.unwrap_or(3);
	Ok(GalaxyShardPolicy {
		systems,
		index_systems,
		zstd_level: i32::try_from(zstd_level)?,
	})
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

	#[derive(Parser, Debug)]
	struct LegacyPaths {
		#[arg(long)]
		token_file: PathBuf,
		#[arg(long)]
		state_dir: PathBuf,
		#[arg(long)]
		journal_dir: PathBuf,
		#[arg(long)]
		archive_file: PathBuf,
		#[arg(long)]
		commander_sql_config: PathBuf,
	}

	#[test]
	fn moves_legacy_config_and_keeps_path_targets_and_comments() -> Result<()> {
		use std::fs;
		let directory = tempfile::tempdir()?;
		let root = directory.path();
		let app = "edda-collector";
		// Keep shared discovery inside the fixture without selecting any app settings.
		fs::write(root.join("edda.toml"), "")?;
		let old_dir = root.join("apps").join(app);
		let old = old_dir.join("config.toml");
		let new = root.join(app).join("config.toml");
		let state = Path::new("data").join("state");
		let absolute_dir = root.join("journals");
		let absolute_file = root.join("archive");
		fs::create_dir_all(old_dir.join(&state))?;
		fs::create_dir(&absolute_dir)?;
		for file in [
			old_dir.join("collector.token"),
			root.join("commander.toml"),
			absolute_file.clone(),
		] {
			fs::write(file, "fixture")?;
		}
		let absolute_lines = format!(
			"journal-dir = '{}' # absolute directory\narchive_file  =  '{}'\n",
			absolute_dir.display(),
			absolute_file.display(),
		);
		let config = format!(
			"# collector settings\ntoken_file = 'collector.token' # credential location\nstate_dir = '{}'\n{absolute_lines}commander_sql_config = '../../commander.toml'\n# end\n",
			state.display(),
		);
		fs::write(&old, config)?;
		let parse = |args: Vec<OsString>| {
			parse_settings::<LegacyPaths>(
				app,
				root,
				std::iter::once(app.into()).chain(args),
				None,
				&mut [],
				|_| None,
			)
		};
		let before = parse(vec!["--config".into(), old.as_os_str().into()])?;
		assert!(old.is_file());
		assert!(!new.exists());
		let after = parse(vec![])?;
		let again = parse(vec![])?;
		for (before, after, again) in [
			(before.token_file, after.token_file, again.token_file),
			(before.state_dir, after.state_dir, again.state_dir),
			(before.journal_dir, after.journal_dir, again.journal_dir),
			(before.archive_file, after.archive_file, again.archive_file),
			(
				before.commander_sql_config,
				after.commander_sql_config,
				again.commander_sql_config,
			),
		] {
			assert_eq!(fs::canonicalize(before)?, fs::canonicalize(&after)?);
			assert_eq!(after, again);
		}
		assert!(!old.exists());
		let moved = fs::read_to_string(&new)?;
		assert!(moved.starts_with("# collector settings\n"));
		assert!(moved.contains("' # credential location\n"));
		assert!(moved.contains(&absolute_lines));
		assert!(moved.ends_with("# end\n"));
		Ok(())
	}

	#[test]
	fn conflicting_legacy_configs_are_untouched() -> Result<()> {
		use std::fs;
		let directory = tempfile::tempdir()?;
		let root = directory.path();
		let app = "edda-collector";
		fs::write(root.join("edda.toml"), "")?;
		let old = root.join("apps").join(app).join("config.toml");
		let new = root.join(app).join("config.toml");
		for (path, data) in [(&old, "# old\n"), (&new, "# new\n")] {
			fs::create_dir_all(path.parent().unwrap())?;
			fs::write(path, data)?;
		}
		let error = parse_settings::<Settings>(app, root, [app.into()], None, &mut [], |_| None)
			.unwrap_err()
			.to_string();
		assert!(error.contains(&old.display().to_string()));
		assert!(error.contains(&new.display().to_string()));
		assert!(error.contains(&format!(
			"Remove {} after merging any changes into {}",
			old.display(),
			new.display(),
		)));
		assert_eq!(fs::read_to_string(old)?, "# old\n");
		assert_eq!(fs::read_to_string(new)?, "# new\n");
		Ok(())
	}

	#[test]
	fn working_directory_config_takes_precedence_over_the_old_location() -> Result<()> {
		use std::fs;
		let directory = tempfile::tempdir()?;
		let root = directory.path();
		let app = "edda-collector";
		let old = root.join("apps").join(app).join("config.toml");
		fs::create_dir_all(old.parent().unwrap())?;
		fs::write(&old, "server = 'old'\ntoken_file = 'old.token'\n")?;
		fs::write(root.join("edda.toml"), "")?;
		fs::write(
			root.join("config.toml"),
			"server = 'local'\ntoken_file = 'local.token'\n",
		)?;
		let settings =
			parse_settings::<Settings>(app, root, [app.into()], None, &mut [], |_| None)?;
		assert_eq!(settings.server, "local");
		assert_eq!(settings.token_file, root.join("local.token"));
		assert!(old.is_file());
		assert!(!root.join(app).join("config.toml").exists());
		Ok(())
	}

	#[test]
	fn shared_config_selects_each_app_and_resolves_paths_from_its_file() {
		use std::fmt::Write as _;
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		let child = root.join("nested/work");
		std::fs::create_dir_all(&child).unwrap();
		let mut shared = String::from("[reader]\ntoken_file='profile.token'\n");
		for application in APPLICATIONS {
			writeln!(
				shared,
				"[{application}]\nserver='{application}'\ntoken_file='{application}.token'"
			)
			.unwrap();
		}
		std::fs::write(root.join("edda.toml"), shared).unwrap();
		std::fs::write(
			child.join("config.toml"),
			"server='legacy'\ntoken_file='legacy.token'",
		)
		.unwrap();
		for application in APPLICATIONS {
			let parse = |extra: &[&str]| {
				parse_settings::<Settings>(
					application,
					&child,
					std::iter::once(*application)
						.chain(extra.iter().copied())
						.map(Into::into),
					None,
					&mut [],
					|_| None,
				)
				.unwrap()
			};
			let parsed = parse(&[]);
			assert_eq!(parsed.server, *application);
			assert_eq!(parsed.token_file, root.join(format!("{application}.token")));
			assert_eq!(parse(&["--server=override"]).server, "override");
		}
	}

	#[test]
	fn other_app_settings_are_ignored_by_ingest_api() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		std::fs::write(
			root.join("edda.toml"),
			"[edda-ingest-api]\nserver='ingest'\ntoken_file='ingest.token'\n\
			[edda-ui]\nupstream='http://127.0.0.1:8733'\ndashboard_dir='assets'\n\
			[galaxy-maintenance.tiers.full]\nshard_systems=1000000\n",
		)
		.unwrap();
		let parsed = parse_settings::<Settings>(
			"edda-ingest-api",
			root,
			["edda-ingest-api"].into_iter().map(Into::into),
			None,
			&mut [],
			|_| None,
		)
		.unwrap();
		assert_eq!(parsed.server, "ingest");
		assert_eq!(parsed.token_file, root.join("ingest.token"));
	}

	#[test]
	fn config_selection_prefers_cli_then_environment_then_shared_then_legacy() {
		let directory = tempfile::tempdir().unwrap();
		let root = directory.path();
		let app = "edda-collector";
		std::fs::create_dir(root.join(app)).unwrap();
		let legacy = root.join(app).join("config.toml");
		let old = root.join("apps").join(app).join("config.toml");
		std::fs::create_dir_all(old.parent().unwrap()).unwrap();
		std::fs::write(&old, "server='old'\ntoken_file='old.token'").unwrap();
		let shared = root.join("edda.toml");
		std::fs::write(&legacy, "server='legacy'\ntoken_file='legacy.token'").unwrap();
		std::fs::write(
			&shared,
			"[edda-collector]\nserver='shared'\ntoken_file='shared.token'",
		)
		.unwrap();
		std::fs::write(
			root.join("environment.toml"),
			"[edda-collector]\nserver='env'\ntoken-file='env.token'",
		)
		.unwrap();
		std::fs::write(
			root.join("explicit.toml"),
			"server='cli-file'\ntoken_file='cli-file.token'",
		)
		.unwrap();
		let parse = |args: &[&str], selected: Option<&str>| {
			parse_settings::<Settings>(
				app,
				root,
				std::iter::once(app)
					.chain(args.iter().copied())
					.map(Into::into),
				None,
				&mut [],
				|key| {
					(key == "EDDA_CONFIG")
						.then_some(selected)
						.flatten()
						.map(Into::into)
				},
			)
		};
		assert_eq!(
			parse(&["--config=explicit.toml"], Some("environment.toml"))
				.unwrap()
				.server,
			"cli-file"
		);
		let environment = parse(&[], Some("environment.toml")).unwrap();
		assert_eq!(environment.server, "env");
		assert_eq!(environment.token_file, root.join("env.token"));
		assert!(parse(&[], Some("missing.toml")).is_err());
		assert_eq!(parse(&[], None).unwrap().server, "shared");
		assert_eq!(
			parse(
				&[
					"--no-config",
					"--server=manual",
					"--token-file=manual.token"
				],
				Some("missing.toml")
			)
			.unwrap()
			.server,
			"manual"
		);
		assert_eq!(
			std::fs::read_to_string(&old).unwrap(),
			"server='old'\ntoken_file='old.token'"
		);
		assert_eq!(
			std::fs::read_to_string(&legacy).unwrap(),
			"server='legacy'\ntoken_file='legacy.token'"
		);
		std::fs::remove_file(old).unwrap();
		std::fs::write(&shared, "[edda-events-client]\nspeak=true").unwrap();
		let legacy_settings = parse(&[], None).unwrap();
		assert_eq!(legacy_settings.server, "legacy");
		assert_eq!(
			legacy_settings.token_file,
			root.join(app).join("legacy.token")
		);
		let selected_without_table = parse(&[], Some("edda.toml")).unwrap();
		assert_eq!(selected_without_table.server, "legacy");
		assert_eq!(
			selected_without_table.token_file,
			root.join(app).join("legacy.token")
		);
	}

	#[test]
	fn unknown_shared_tables_and_active_keys_are_rejected_without_values() {
		let directory = tempfile::tempdir().unwrap();
		for (source, message) in [
			(
				"[edda-collecter]\nserver='private-value'",
				"unknown connection profile section or application table",
			),
			(
				"[edda-collector]\nunknown='private-value'",
				"unknown configuration key: unknown",
			),
			(
				"edda-collector='private-value'",
				"application configuration sections must be tables",
			),
		] {
			std::fs::write(directory.path().join("edda.toml"), source).unwrap();
			let error = parse_settings::<Settings>(
				"edda-collector",
				directory.path(),
				["edda-collector".into()],
				None,
				&mut [],
				|_| None,
			)
			.unwrap_err();
			assert_eq!(error.to_string(), message);
		}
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

#[cfg(test)]
mod shard_policy_tests {
	use super::*;

	#[test]
	fn applies_tier_defaults_and_overrides() -> Result<()> {
		let config = toml::from_str(
			r#"
[galaxy-maintenance.tiers.full]
shard_systems = 3
index_systems = true
zstd_level = 9
[galaxy-maintenance.tiers."1month"]
shard_systems = "whole"
[galaxy-maintenance.tiers."7days"]
shard_systems = 8
index_systems = false
[galaxy-maintenance.tiers."1day"]
shard_systems = 1
"#,
		)?;
		for (tier, default, override_count, index) in [
			("full", Some(1_000_000), Some(3), true),
			("1month", Some(10_000), None, true),
			("7days", None, Some(8), false),
			("1day", None, Some(1), true),
		] {
			let defaults = shard_policy(None, tier)?;
			assert_eq!(defaults.systems.map(std::num::NonZeroU64::get), default);
			assert_eq!(defaults.index_systems, tier != "full");
			let configured = shard_policy(Some(&config), tier)?;
			assert_eq!(
				configured.systems.map(std::num::NonZeroU64::get),
				override_count
			);
			assert_eq!(configured.index_systems, index);
			assert_eq!(configured.zstd_level, if tier == "full" { 9 } else { 3 });
		}
		Ok(())
	}
}
