//! Lets a configuration file set the command-line options of an Eddington program.
//!
//! Each program defines its options with [`clap`]. This crate finds the configuration file,
//! turns its settings into options, adds them to those of the command line, and lets clap
//! parse the result. So a setting has the name, the values and the checks of its option.
//!
//! It only finds and reads settings. What an option means is up to the program. It does not
//! open the credential files that a setting names.
//!
//! # The shared file
//!
//! All programs can share one file, `eddington.toml`. It has two kinds of tables:
//!
//! - An *application table*, such as `[edd-ingest-api]`, has the options of one program.
//! - A *connection table* has settings that several programs need: `[reader]` for the API
//!   and a reader token, `[catalog]` for reading the material catalog, `[demand]` for the
//!   cache controller, and `[management]` for the database of `eddington catalog`. Each
//!   setting in them is a [`Binding`]. A program names the bindings that it uses, and gets
//!   no others.
//!
//! ```toml
//! [reader]
//! server = "http://127.0.0.1:8733"
//! token_file = "secrets/reader.token"
//! allow_insecure_http = true
//!
//! [edd-events-client]
//! state_dir = "state/events"
//! events = ["Touchdown", "Docked"]
//! ```
//!
//! In an application table:
//!
//! - The key is the name of the option without the dashes in front. `state_dir` and
//!   `state-dir` are both `--state-dir`.
//! - A value is a text, an integer, or a list of texts, which are joined with commas. For
//!   an option without a value, it is `true` or `false`. `false` means that the option is
//!   not given.
//! - A relative path starts at the folder of the file, if the key ends in `_file` or
//!   `_dir`, or is `commander_sql_config`. On the command line and in an environment
//!   variable, it starts at the working directory.
//! - Options of a subcommand can't be set, except for those in [`SubcommandBindings`].
//! - Some programs have further tables inside their own: see [`NestedTable`].
//!
//! Four other tables may be there, and this crate does not look into them. `eddington run`
//! reads `[roles]` and `[databases]`, and `eddington peer` reads `[peers]`. No program reads
//! `[galaxy-maintenance]` any more, but old files may still have it. Any other table is an
//! error, since this crate has a fixed list of Eddington's programs. So a new program can
//! have a table of its own only after its name was added here. An unknown key is an error in
//! a connection table and in the program's own table. The file must be UTF-8 and at most 64
//! KiB.
//!
//! # Which file is used
//!
//! The first of these that has settings for the program:
//!
//! 1. The file that `--config PATH` names, or else the variable `EDDINGTON_CONFIG`. It is an
//!    error if this file does not exist.
//! 2. The nearest `eddington.toml`, in the working directory or a folder above it. It is
//!    only looked for if step 1 names no file.
//! 3. `config.toml` in the working directory, then `<program>/config.toml` below it, such as
//!    `edd-collector/config.toml`.
//!
//! The files of step 3 are *flat*: they have the options of one program, without a table
//! header. The file of step 1 can be flat too. Without any file, the program has only the
//! command line and its defaults.
//!
//! The connection tables can come from another file, the first of these:
//!
//! 1. The file that `--profile PATH` names, or else the variable `EDDINGTON_PROFILE`.
//! 2. The file that `--config` or `EDDINGTON_CONFIG` names, if it is not flat.
//! 3. The nearest `eddington.toml`.
//!
//! With `--no-config`, no file of either list is used, except for the one that the option
//! `--profile` names.
//!
//! This crate adds the options `--config` and `--no-config` to each program that it parses,
//! and `--profile` to those that use bindings. They are part of `--help`. The program must
//! not define them itself.
//!
//! # Which value wins
//!
//! 1. The option on the command line.
//! 2. The environment variable of the [`Binding`], if it has one. Other options have no
//!    variable here.
//! 3. The program's own settings.
//! 4. The connection table.
//! 5. The default of the option.
//!
//! # Older names
//!
//! Names from earlier versions still work, with a warning on the standard error output:
//! `edda.toml` for `eddington.toml`, tables and folders that begin with `edda-` instead of
//! `edd-`, and variables that begin with `EDDA_` instead of `EDDINGTON_`. The short form
//! `EDD_` works without a warning. If a program finds its settings in
//! `apps/<program>/config.toml`, it moves the file to `<program>/config.toml`, and says so.
//!
//! # Entry points
//!
//! - [`parse`] is for a program that has only options of its own.
//! - [`try_parse_profile_from`] is for a program that also uses connection tables.
//! - [`try_parse_with_tables_from`] is for one with nested tables.
//! - [`parse_or_exit`] turns the result of a `try_` function into the usual behavior of a
//!   program: help or a message, and then the end of the process.
//! - [`ConnectionSources`] is for a launcher that must know what is configured before it
//!   starts another program.
//! - [`shared_application`] and [`discover_shared`] are for programs that parse their
//!   command line themselves.
//!
//! ```
//! use clap::Parser;
//! use edd_config::{Bindings, READER_SERVER, READER_TOKEN, try_parse_profile_from};
//! use std::path::PathBuf;
//!
//! #[derive(Parser)]
//! struct Options {
//!     #[arg(long)]
//!     server: String,
//!     #[arg(long)]
//!     token_file: PathBuf,
//!     #[arg(long, default_value_t = 2)]
//!     poll_seconds: u64,
//! }
//!
//! let folder = tempfile::tempdir()?;
//! std::fs::write(
//!     folder.path().join("eddington.toml"),
//!     "[reader]
//!     server = 'http://127.0.0.1:8733'
//!     token_file = 'reader.token'
//!     [edd-events-client]
//!     poll_seconds = 10",
//! )?;
//!
//! let options: Options = try_parse_profile_from(
//!     "edd-events-client",
//!     folder.path(),
//!     ["events", "--server=http://127.0.0.1:9000"].map(Into::into),
//!     Bindings { root: &[READER_SERVER, READER_TOKEN], subcommand: None },
//!     |_variable| None,
//! )?;
//! assert_eq!(options.server, "http://127.0.0.1:9000");
//! assert_eq!(options.token_file, folder.path().join("reader.token"));
//! assert_eq!(options.poll_seconds, 10);
//! # Ok::<(), anyhow::Error>(())
//! ```
//!
//! # Private values in errors
//!
//! An error about a file does not quote its values, only a key or a line number. But if a
//! value has the right type and the option refuses it, the error is a [`clap::Error`], which
//! does quote it. A program whose errors are read by others must replace it.
mod legacy;
mod profile;

use anyhow::{Context, Result, bail, ensure};
use clap::{Arg, ArgAction, Parser};
pub use profile::{
	Binding, CATALOG_DATABASE, CATALOG_USER, ConnectionSources, DEMAND_HTTP, DEMAND_NAMESPACE,
	DEMAND_SERVER, DEMAND_TOKEN, MANAGEMENT_DATABASE, READER_COMMANDER, READER_HTTP, READER_SERVER,
	READER_TOKEN,
};
use profile::{Profile, Setting};
use std::{
	ffi::OsString,
	io::Read,
	path::{Path, PathBuf},
};

/// Reads the settings of a program from its command line and the configuration file.
///
/// `application` is the name of its table in the shared file, such as `edd-collector`. The
/// program does not get the connection tables.
///
/// It ends the process for `--help` and `--version`, and with a message if the options are
/// invalid, whether they come from the command line or the file.
///
/// # Errors
///
/// Returns an error if a file that was named does not exist, or the file that is used can't
/// be read, is not valid TOML, or has an unknown key or a value of the wrong type.
pub fn parse<T: Parser>(application: &str) -> Result<T> {
	parse_or_exit(try_parse_from(application, std::env::args_os()))
}

/// Like [`parse`], for the given arguments. The first one is the name of the program.
///
/// # Errors
///
/// Returns the same errors as [`parse`], and one if `input` is empty.
pub fn parse_from<T: Parser>(
	application: &str,
	input: impl IntoIterator<Item = OsString>,
) -> Result<T> {
	parse_or_exit(try_parse_from(application, input))
}

/// Ends the process if the result is a [`clap::Error`], and returns any other result.
///
/// Clap also uses errors for `--help` and `--version`. These are printed to the standard
/// output, and the process ends with status 0. A real error goes to the standard error
/// output, and the status is 2.
///
/// # Errors
/// Returns every other error unchanged.
pub fn parse_or_exit<T>(parsed: Result<T>) -> Result<T> {
	parsed.map_err(|error| match error.downcast::<clap::Error>() {
		Ok(clap) => clap.exit(),
		Err(other) => other,
	})
}

/// Like [`parse_from`], but never ends the process.
///
/// Use it if a message of the parser must not be printed as it is, since it can quote a
/// value.
///
/// # Errors
///
/// Returns the same errors as [`parse_from`]. Invalid options are a [`clap::Error`] inside
/// the [`anyhow::Error`], and so are requests for help and for the version.
pub fn try_parse_from<T: Parser>(
	application: &str,
	input: impl IntoIterator<Item = OsString>,
) -> Result<T> {
	parse_settings(application, Path::new(""), input, None, &mut [], |key| {
		std::env::var_os(key)
	})
}

/// A table inside the program's own table, such as `[edd-ingest-api.eddn]`.
///
/// It is for settings that are not options of the command line.
/// [`try_parse_with_tables_from`] finds it, and [`decode`](Self::decode) reads it.
#[derive(Debug)]
pub struct NestedTable<'a> {
	name: &'a str,
	found: Option<(toml::Value, PathBuf)>,
}

impl NestedTable<'_> {
	/// The settings of the table, and the folder of the file that they come from.
	///
	/// Returns `None` if the program's settings have no such table. Relative paths in it are
	/// not resolved: join them to the folder.
	///
	/// # Errors
	/// Returns an error if it is not a table or does not fit `C`. The message names the
	/// table, but neither the setting nor its value.
	pub fn decode<C: serde::de::DeserializeOwned>(self) -> Result<Option<(C, PathBuf)>> {
		decode_table(self.name, self.found)
	}
}

/// Like [`try_parse_from`], for a program that has tables inside its own.
///
/// `names` are the names of these tables without that of the program, such as `eddn`. The
/// result has one [`NestedTable`] for each, in the same order, whether it exists or not.
///
/// # Errors
/// Returns the same errors as [`try_parse_from`]. A nested table that is not in `names` is
/// an unknown key. Mistakes inside the named tables are found by [`NestedTable::decode`].
pub fn try_parse_with_tables_from<'a, T: Parser, const N: usize>(
	application: &str,
	names: [&'a str; N],
	input: impl IntoIterator<Item = OsString>,
) -> Result<(T, [NestedTable<'a>; N])> {
	let mut tables = names.map(|name| NestedTable { name, found: None });
	let args = parse_settings(
		application,
		Path::new(""),
		input,
		None,
		&mut tables,
		|key| std::env::var_os(key),
	)?;
	Ok((args, tables))
}

/// Reads one application table of the shared file as it is, without a command line.
///
/// Use it to look at the settings of another program. The file is the one that `config`
/// names, or else the variable `EDDINGTON_CONFIG`, or else the nearest one, as
/// [`discover_shared`] finds it from the working directory. A flat file is not accepted.
///
/// Returns the path of the file, and the table without any changes: its keys are not checked
/// and its paths are not resolved. The result is `None` if there is no shared file, or it
/// has no table for `application`.
///
/// # Errors
/// Returns an error if a file that was named does not exist, or if the file can't be read or
/// is not a valid shared file.
pub fn shared_application(
	application: &str,
	config: Option<&Path>,
) -> Result<Option<(PathBuf, toml::Table)>> {
	let path = match config
		.map(Path::to_owned)
		.or_else(|| environment("EDDINGTON_CONFIG").map(PathBuf::from))
	{
		Some(path) => Some(path),
		None => discover_shared(Path::new("."))?,
	};
	let Some(path) = path else {
		return Ok(None);
	};
	let mut document =
		Profile::read(path.clone()).with_context(|| format!("cannot use {}", path.display()))?;
	Ok(document.take_application(application))
}

/// Reads one nested table of the shared file, for a program that parses its command line
/// without this crate.
///
/// The file is chosen as for [`shared_application`]. `table` is the name of the nested table
/// alone. Returns its settings and the folder of the file, like [`NestedTable::decode`], or
/// `None` if the file, the application table or the nested table is missing.
///
/// # Errors
/// Returns the errors of [`shared_application`], and one if the nested table does not fit
/// `C`. It is also an error if the application table has other keys. The program does not
/// read them, and otherwise nobody would notice.
pub fn shared_application_table<C: serde::de::DeserializeOwned>(
	application: &str,
	table: &str,
	config: Option<&Path>,
) -> Result<Option<(C, PathBuf)>> {
	let Some((path, mut settings)) = shared_application(application, config)? else {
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
				// The message can quote a value.
				.map_err(|_withheld| anyhow::anyhow!("invalid {table} configuration"))?;
			Ok((decoded, path.parent().unwrap_or(Path::new("")).to_owned()))
		})
		.transpose()
}

/// Connection settings that only one subcommand of a program has options for.
///
/// They can also be in the program's own table, like its other options. If another
/// subcommand is called, or [`opt_out_flag`](Self::opt_out_flag) is given, these settings are
/// ignored wherever they are, except on the command line.
#[derive(Debug)]
pub struct SubcommandBindings<'a> {
	/// The subcommand, as it is typed. Parsing panics if the program does not have it.
	pub name: &'a str,
	/// The settings, for options of the subcommand.
	pub bindings: &'a [Binding],
	/// An option that says that the connection is not needed, without its dashes.
	///
	/// For example, a search around a commander asks a server for their position. With an
	/// option that names a file with the position, it must not demand a server.
	pub opt_out_flag: &'a str,
}

/// The connection settings that a program uses.
///
/// Each must have an option in the program with the name [`Binding::flag`]. The default
/// value has none.
#[derive(Debug, Default)]
pub struct Bindings<'a> {
	/// Those for options of the program itself, given before a subcommand.
	pub root: &'a [Binding],
	/// Those for options of one subcommand, if there are any.
	pub subcommand: Option<SubcommandBindings<'a>>,
}

/// Like [`try_parse_from`], for a program that also uses the connection tables.
///
/// - `directory` takes the place of the working directory in the search for files. An empty
///   path is the working directory itself. Relative paths in options are not changed.
/// - `bindings` are the connection settings that the program wants.
/// - `env` looks up an environment variable. Programs pass [`std::env::var_os`], and tests a
///   function of their own. It is also asked for the
///   [older names](crate#older-names).
///
/// # Errors
/// Returns the same errors as [`try_parse_from`], and one if a connection table is invalid
/// or a file that `--profile` or `EDDINGTON_PROFILE` names does not exist.
pub fn try_parse_profile_from<T: Parser>(
	application: &str,
	directory: &Path,
	input: impl IntoIterator<Item = OsString>,
	bindings: Bindings<'_>,
	env: impl Fn(&str) -> Option<OsString>,
) -> Result<T> {
	parse_settings(application, directory, input, Some(bindings), &mut [], env)
}

/// Whether the arguments ask for help or the version, so that nothing else is done.
///
/// It looks for `--help`, `-h`, `--version` and `-V` before a `--`. A program can use it to
/// skip preparations that could fail, since reading the options does not read any file in
/// this case.
///
/// ```
/// use edd_config::help_requested;
///
/// assert!(help_requested(&["program".into(), "search".into(), "--help".into()]));
/// assert!(!help_requested(&["program".into(), "--".into(), "--help".into()]));
/// ```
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
			.or_else(|| lookup("EDDINGTON_CONFIG", env).map(PathBuf::from))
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
		if let Some(name) = application.strip_prefix("edd-") {
			let old = format!("edda-{name}");
			if !exists(&directory.join(application).join("config.toml"))? {
				for base in [directory.to_owned(), directory.join("apps")] {
					let path = base.join(&old).join("config.toml");
					if exists(&path)? {
						eprintln!(
							"warning: {old}/config.toml is deprecated, use {application}/config.toml"
						);
						return Ok((path.clone(), read_table(&path, "TOML configuration")?));
					}
				}
			}
		}
		legacy::read_app_config(application, directory, messages)
	}
}

/// Finds the shared configuration file that is nearest to a folder.
///
/// It looks for `eddington.toml` in `directory` and then in each folder above it. An empty
/// path is the working directory. In each folder it also accepts the older name `edda.toml`,
/// with a warning on the standard error output. The file is not read. `None` means that
/// there is none.
///
/// It does not look at the variable `EDDINGTON_CONFIG`.
///
/// # Errors
/// Returns an error if it can't tell whether a file exists, for example because a folder
/// can't be accessed.
pub fn discover_shared(directory: &Path) -> Result<Option<PathBuf>> {
	let directory = std::path::absolute(if directory.as_os_str().is_empty() {
		Path::new(".")
	} else {
		directory
	})?;
	for ancestor in directory.ancestors() {
		let path = ancestor.join("eddington.toml");
		if exists(&path)? {
			return Ok(Some(path));
		}
		let old = ancestor.join("edda.toml");
		if exists(&old)? {
			eprintln!("warning: edda.toml is deprecated, use eddington.toml");
			return Ok(Some(old));
		}
	}
	Ok(None)
}

fn exists(path: &Path) -> Result<bool> {
	path.try_exists()
		.with_context(|| format!("cannot look for {}", path.display()))
}

/// The name of the folder for credentials and state inside `base`: `.eddington`.
///
/// If only the older folder `.edda` exists there, it returns that name instead, with a
/// warning on the standard error output. It creates nothing. The result is the name alone,
/// so join it to `base` yourself.
#[must_use]
pub fn state_root(base: &Path) -> &'static str {
	if matches!(base.join(".eddington").try_exists(), Ok(false)) && base.join(".edda").is_dir() {
		eprintln!("warning: .edda/ is deprecated, use .eddington/");
		".edda"
	} else {
		".eddington"
	}
}

fn lookup(key: &str, env: &impl Fn(&str) -> Option<OsString>) -> Option<OsString> {
	if let Some(value) = env(key) {
		return Some(value);
	}
	let suffix = key.strip_prefix("EDDINGTON_")?;
	env(&format!("EDD_{suffix}")).or_else(|| {
		env(&format!("EDDA_{suffix}")).inspect(|_| {
			eprintln!("warning: EDDA_{suffix} is deprecated, use {key}");
		})
	})
}

/// Reads an environment variable of Eddington, also under its older names.
///
/// `key` is the present name, which begins with `EDDINGTON_`. If it is not set, the names
/// that begin with `EDD_` and `EDDA_` are tried, the last with a warning on the standard
/// error output. A key without that beginning has no other names. A variable that is set to
/// an empty text counts as set.
#[must_use]
pub fn environment(key: &str) -> Option<OsString> {
	lookup(key, &|name| std::env::var_os(name))
}

const CONFIG_SIZE_LIMIT: usize = 64 * 1024;

fn read_config_text(path: &Path, label: &str) -> Result<String> {
	let mut bytes = Vec::new();
	std::fs::File::open(path)
		.with_context(|| format!("cannot open {label}"))?
		.take(CONFIG_SIZE_LIMIT as u64 + 1)
		.read_to_end(&mut bytes)?;
	ensure!(bytes.len() <= CONFIG_SIZE_LIMIT, "{label} exceeds 64 KiB");
	String::from_utf8(bytes)
		.map_err(|error| error.utf8_error())
		.with_context(|| format!("{label} must be UTF-8"))
}

fn parse_config_table(source: &str, label: &str) -> Result<toml::Table> {
	parse_private_toml(source, label)
}

/// Parses a TOML document that can hold private values.
///
/// `label` says in an error which document it is, such as `peer configuration`.
///
/// # Errors
/// Returns an error with the label, and the line if it is known, for example
/// `invalid peer configuration at line 3`. The message of the TOML parser would quote the
/// text. It is left out, so the error does not say what is wrong.
pub fn parse_private_toml<C: serde::de::DeserializeOwned>(source: &str, label: &str) -> Result<C> {
	toml::from_str(source).map_err(|error| invalid_toml(source, label, error.span()))
}

fn invalid_toml(source: &str, label: &str, span: Option<std::ops::Range<usize>>) -> anyhow::Error {
	match span.and_then(|span| source.get(..span.start)) {
		Some(before) => {
			let line = 1 + before.matches('\n').count();
			anyhow::anyhow!("invalid {label} at line {line}")
		}
		None => anyhow::anyhow!("invalid {label}"),
	}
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
				.help("Configuration file. Without it, the one in EDDINGTON_CONFIG, or else the nearest eddington.toml in this folder or one above"),
		)
		.arg(
			Arg::new("no_config")
				.long("no-config")
				.global(profile)
				.action(ArgAction::SetTrue)
				.help(if profile {
					"Read no configuration file, and a connection profile only with --profile"
				} else {
					"Read no configuration file"
				}),
		);
	if profile {
		command = command.arg(
			Arg::new("profile")
				.long("profile")
				.value_name("PATH")
				.global(true)
				.help("File with servers and token files that several programs share. Without it, the one in EDDINGTON_PROFILE, or else the configuration file"),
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
	for table in nested {
		table.found = sources
			.config
			.remove(table.name)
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

#[cfg(test)]
mod tests {
	use super::{profile::APPLICATIONS, *};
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
	fn an_invalid_document_names_its_line_and_not_its_text() {
		const SECRET: &str = "synthetic-private-value";
		let source = format!("a = 1\nb = 'ü'\ntoken = {SECRET}\n");
		let error = parse_private_toml::<toml::Table>(&source, "configuration").unwrap_err();
		assert_eq!(error.to_string(), "invalid configuration at line 3");
		assert!(!format!("{error:?}").contains(SECRET));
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
		let app = "edd-collector";
		// Keep shared discovery inside the fixture without selecting any app settings.
		fs::write(root.join("eddington.toml"), "")?;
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
		let app = "edd-collector";
		fs::write(root.join("eddington.toml"), "")?;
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
		let app = "edd-collector";
		let old = root.join("apps").join(app).join("config.toml");
		fs::create_dir_all(old.parent().unwrap())?;
		fs::write(&old, "server = 'old'\ntoken_file = 'old.token'\n")?;
		fs::write(root.join("eddington.toml"), "")?;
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
		std::fs::write(root.join("eddington.toml"), shared).unwrap();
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
			root.join("eddington.toml"),
			"[edd-ingest-api]\nserver='ingest'\ntoken_file='ingest.token'\n\
			[edd-ui]\nupstream='http://127.0.0.1:8733'\ndashboard_dir='assets'\n\
			[galaxy-maintenance.tiers.full]\nshard_systems=1000000\n",
		)
		.unwrap();
		let parsed = parse_settings::<Settings>(
			"edd-ingest-api",
			root,
			["edd-ingest-api"].into_iter().map(Into::into),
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
		let app = "edd-collector";
		std::fs::create_dir(root.join(app)).unwrap();
		let legacy = root.join(app).join("config.toml");
		let old = root.join("apps").join(app).join("config.toml");
		std::fs::create_dir_all(old.parent().unwrap()).unwrap();
		std::fs::write(&old, "server='old'\ntoken_file='old.token'").unwrap();
		let shared = root.join("eddington.toml");
		std::fs::write(&legacy, "server='legacy'\ntoken_file='legacy.token'").unwrap();
		std::fs::write(
			&shared,
			"[edd-collector]\nserver='shared'\ntoken_file='shared.token'",
		)
		.unwrap();
		std::fs::write(
			root.join("environment.toml"),
			"[edd-collector]\nserver='env'\ntoken-file='env.token'",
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
					(key == "EDDINGTON_CONFIG")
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
		parse(&[], Some("missing.toml")).unwrap_err();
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
		std::fs::write(&shared, "[edd-events-client]\nspeak=true").unwrap();
		let legacy_settings = parse(&[], None).unwrap();
		assert_eq!(legacy_settings.server, "legacy");
		assert_eq!(
			legacy_settings.token_file,
			root.join(app).join("legacy.token")
		);
		let selected_without_table = parse(&[], Some("eddington.toml")).unwrap();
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
				"[edd-collecter]\nserver='private-value'",
				"unknown connection profile section or application table",
			),
			(
				"[edd-collector]\nunknown='private-value'",
				"unknown configuration key: unknown",
			),
			(
				"edd-collector='private-value'",
				"application configuration sections must be tables",
			),
		] {
			std::fs::write(directory.path().join("eddington.toml"), source).unwrap();
			let error = parse_settings::<Settings>(
				"edd-collector",
				directory.path(),
				["edd-collector".into()],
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
			"edd-config-{}-{}",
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
			"invalid TOML configuration at line 1"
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
