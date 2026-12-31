//! Translate the previous launcher syntax and its development defaults in process.
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use edd_config::{
	CATALOG_DATABASE, CATALOG_USER, ConnectionSources, READER_HTTP, READER_SERVER, READER_TOKEN,
};
use std::{
	ffi::{OsStr, OsString},
	path::PathBuf,
};

#[derive(Parser)]
#[command(
	about = "Start mcp, mcp-preflight or events in a checkout of the Eddington repository, with defaults for an API on this computer"
)]
struct Args {
	/// Folder of the checkout. The client starts there, so paths in its options are relative
	/// to it.
	#[arg(long, default_value = ".", global = true)]
	workspace: PathBuf,
	/// Has no effect any more. Accepted for older settings.
	#[arg(long, global = true)]
	bin_dir: Option<PathBuf>,
	/// Settings file for the client, relative to the checkout. Without it, the client looks
	/// for one itself.
	#[arg(long, global = true)]
	config: Option<PathBuf>,
	/// Shared settings file for the connection to the server, relative to the checkout.
	/// Without it, eddington.toml if there is one.
	#[arg(long, global = true)]
	profile: Option<PathBuf>,
	#[command(subcommand)]
	client: Client,
}

#[derive(Subcommand)]
enum Client {
	/// Let an AI assistant ask Eddington questions, as an MCP server.
	Mcp {
		/// More options for the client, after --. See `eddington mcp --help`.
		#[arg(last = true, allow_hyphen_values = true)]
		arguments: Vec<OsString>,
	},
	/// Check whether the API and the material catalog can be read.
	McpPreflight {
		/// More options for the client, after --. See `eddington mcp --help`.
		#[arg(last = true, allow_hyphen_values = true)]
		arguments: Vec<OsString>,
	},
	/// Show a commander's live events. Add -- --speak to speak them too, on a Mac.
	Events {
		/// More options for the client, after --. See `eddington events --help`.
		#[arg(last = true, allow_hyphen_values = true)]
		arguments: Vec<OsString>,
	},
}

fn command(args: Args, env: impl Fn(&str) -> Option<OsString>) -> Result<(PathBuf, Vec<OsString>)> {
	let workspace =
		std::fs::canonicalize(args.workspace).context("cannot find the folder of --workspace")?;
	let preflight = matches!(args.client, Client::McpPreflight { .. });
	let (package, mut extra, catalog) = match args.client {
		Client::Mcp { arguments } | Client::McpPreflight { arguments } => {
			("edd-mcp-server", arguments, true)
		}
		Client::Events { arguments } => ("edd-events-client", arguments, false),
	};
	let mut command: Vec<OsString> = vec![package.into()];
	if preflight {
		command.push("preflight".into());
	}
	if let Some(config) = args.config {
		extra.splice(..0, [OsString::from("--config"), config.into_os_string()]);
	}
	if let Some(profile) = args.profile {
		extra.splice(..0, [OsString::from("--profile"), profile.into_os_string()]);
	}
	if !edd_config::help_requested(&extra) {
		let sources = ConnectionSources::for_launch(package, &workspace, &extra, &env)?;
		let server = sources.launch_value(&extra, READER_SERVER, &env, "http://127.0.0.1:8733");
		let default_http = server.is_some() && !sources.has_override(&extra, READER_HTTP);
		if let Some(server) = server {
			command.extend(["--server".into(), server]);
		}
		if let Some(token) = sources.launch_value(
			&extra,
			READER_TOKEN,
			&env,
			&format!("{}/reader.token", edd_config::state_root(&workspace)),
		) {
			command.extend(["--token-file".into(), token]);
		}
		if default_http {
			command.push("--allow-insecure-http".into());
		}
		if catalog {
			for (binding, default) in [
				(CATALOG_DATABASE, "edda-dev"),
				(CATALOG_USER, "edda_material_reader"),
			] {
				if let Some(value) = sources.launch_value(&extra, binding, &env, default) {
					command.extend([format!("--{}", binding.flag).into(), value]);
				}
			}
		}
	}
	command.extend(extra);
	Ok((workspace, command))
}

/// Whether `arg` is a launcher option, and whether its value is the next argument.
fn launcher_option(arg: &OsStr, names: &[&str]) -> Option<bool> {
	names.iter().find_map(|name| {
		let tail = arg.as_encoded_bytes().strip_prefix(name.as_bytes())?;
		(tail.is_empty() || tail.starts_with(b"=")).then_some(tail.is_empty())
	})
}

/// Split off the leading launcher options and their values.
fn split_options(args: &[OsString]) -> (&[OsString], &[OsString]) {
	let mut index = 0;
	while let Some(separate) = args
		.get(index)
		.and_then(|arg| launcher_option(arg, &[LAUNCHER_ONLY, SHARED].concat()))
	{
		index += 1 + usize::from(separate);
	}
	args.split_at(index.min(args.len()))
}

/// Options that no component has.
const LAUNCHER_ONLY: &[&str] = &["--workspace", "--bin-dir"];
/// Options that the components, and other commands, accept too.
const SHARED: &[&str] = &["--config", "--profile"];

/// Whether the launcher handles these arguments, rather than a component's own
/// parser. Only the first argument that is not a launcher option can name the
/// client, so `--config FILE run mcp` is not a launch.
pub(crate) fn requested(args: &[OsString]) -> bool {
	let (leading, rest) = split_options(args);
	let is_client = rest
		.first()
		.is_some_and(|arg| matches!(arg.to_str(), Some("mcp" | "mcp-preflight" | "events")));
	if !is_client {
		// The launcher's parser explains a missing or wrong client. `--config`
		// alone does not select it.
		return leading.first().is_some_and(|arg| {
			launcher_option(arg, &[LAUNCHER_ONLY, &["--profile"]].concat()).is_some()
		});
	}
	let tail = &rest[1..];
	!leading.is_empty()
		|| split_options(tail).1.is_empty()
		|| tail
			.iter()
			.any(|arg| arg == "--" || launcher_option(arg, LAUNCHER_ONLY).is_some())
}

pub(crate) fn translate(input: Vec<OsString>) -> Result<Vec<OsString>> {
	let (workspace, mut args) = command(Args::parse_from(input), |key| std::env::var_os(key))?;
	std::env::set_current_dir(workspace)?;
	args[0] = if args[0] == "edd-events-client" {
		"events"
	} else {
		"mcp"
	}
	.into();
	Ok(args)
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::{fs, path::Path};

	struct Workspace(PathBuf);
	impl Workspace {
		fn new() -> Self {
			let path = std::env::temp_dir().join(format!("eddington-{}", uuid::Uuid::new_v4()));
			for crate_dir in ["edd-mcp-server", "edd-events-client"] {
				fs::create_dir_all(path.join(crate_dir)).unwrap();
				fs::write(path.join(crate_dir).join("Cargo.toml"), "").unwrap();
			}
			fs::write(path.join("Cargo.toml"), "").unwrap();
			Self(path)
		}

		fn command_args(&self, args: &[&str], env: &[(&str, &str)]) -> Result<Vec<OsString>> {
			let args = Args::try_parse_from(
				["eddington", "--workspace"]
					.into_iter()
					.map(OsString::from)
					.chain([self.0.as_os_str().to_owned()])
					.chain(args.iter().map(OsString::from)),
			)?;
			let command = command(args, |key| {
				env.iter()
					.find(|(name, _)| *name == key)
					.map(|(_, value)| (*value).into())
			})?;
			assert_eq!(command.0, fs::canonicalize(&self.0)?);
			Ok(command.1.into_iter().skip(1).collect())
		}
	}
	impl Drop for Workspace {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}

	#[test]
	fn routes_launcher_syntax_and_leaves_other_commands_alone() {
		for (line, launches) in [
			// Development defaults apply when only launcher options are given.
			("mcp", true),
			("mcp-preflight", true),
			("events", true),
			("--workspace /repo mcp", true),
			("--workspace=/repo mcp", true),
			("--bin-dir=bin events", true),
			("--config c --profile p events", true),
			("--profile p --config c events", true),
			("--config=c --profile=p events", true),
			("--config c mcp -- --no-config", true),
			("mcp --workspace /repo", true),
			("mcp --workspace=/repo", true),
			("events --bin-dir=bin", true),
			("events --config c --profile p", true),
			("events --profile=p --config=c", true),
			("--config c events --profile p", true),
			("events --config c -- --speak", true),
			// The launcher's parser reports these.
			("--workspace=/repo", true),
			("--workspace=/repo --help", true),
			("--profile p", true),
			// Component options select the component's own parser.
			("mcp --help", false),
			("mcp preflight --config c", false),
			("events --speak", false),
			("events --config c --speak", false),
			("mcp --server https://api.example.test --config=c", false),
			// Other commands, even when an argument is named like a client.
			("", false),
			("--help", false),
			("help mcp", false),
			("catalog --config c", false),
			("--config c", false),
			("--config mcp", false),
			("--config c run mcp", false),
			("--config=c run events", false),
			("--config c roles list", false),
			("run mcp --config c", false),
			("--workspaces=/repo mcp", false),
		] {
			let args: Vec<_> = line.split_whitespace().map(OsString::from).collect();
			assert_eq!(requested(&args), launches, "{line}");
		}
	}

	#[test]
	fn launcher_example_profile_reaches_each_companion_without_default_overrides() {
		let workspace = Workspace::new();
		fs::write(
			workspace.0.join("example.toml"),
			include_str!("../../eddington.example.toml"),
		)
		.unwrap();
		for (mode, expected) in [
			("mcp", vec!["--profile", "example.toml"]),
			(
				"mcp-preflight",
				vec!["preflight", "--profile", "example.toml"],
			),
			("events", vec!["--profile", "example.toml"]),
		] {
			let args = workspace
				.command_args(&["--profile", "example.toml", mode], &[])
				.unwrap();
			assert_eq!(
				args,
				expected.into_iter().map(OsString::from).collect::<Vec<_>>()
			);
		}
		let env = [
			("EDDINGTON_PROFILE", "example.toml"),
			("EDDINGTON_READER_TOKEN_FILE", "environment.token"),
		];
		let args = workspace.command_args(&["events"], &env).unwrap();
		assert_eq!(args, ["--token-file", "environment.token"]);
		let args = workspace
			.command_args(&["events", "--", "--token-file=cli.token"], &env)
			.unwrap();
		assert_eq!(args, ["--token-file=cli.token"]);
	}

	#[test]
	fn launcher_selects_and_forwards_companion_config() {
		let workspace = Workspace::new();
		fs::write(
			workspace.0.join("shared.toml"),
			"[edd-events-client]\nserver='https://reader.example.test'\ntoken_file='reader.token'",
		)
		.unwrap();
		let args = workspace
			.command_args(
				&["events", "--config", "shared.toml", "--", "--speak"],
				&[("EDDINGTON_CONFIG", "missing.toml")],
			)
			.unwrap();
		assert_eq!(args, ["--config", "shared.toml", "--speak"]);
		let args = workspace
			.command_args(&["events"], &[("EDDINGTON_CONFIG", "shared.toml")])
			.unwrap();
		assert_eq!(args, [] as [OsString; 0]);
	}

	#[test]
	fn launcher_preserves_unconfigured_loopback_defaults_and_defers_to_app_config() {
		let workspace = Workspace::new();
		let args = workspace.command_args(&["mcp"], &[]).unwrap();
		assert_eq!(
			args,
			[
				"--server",
				"http://127.0.0.1:8733",
				"--token-file",
				".eddington/reader.token",
				"--allow-insecure-http",
				"--catalog-database",
				"edda-dev",
				"--catalog-user",
				"edda_material_reader",
			]
		);
		let config = workspace
			.0
			.join(Path::new("edd-events-client").join("config.toml"));
		fs::write(
			config,
			"server='https://config.example.test'\ntoken_file='config.token'\nallow_insecure_http=false",
		)
		.unwrap();
		let args = workspace
			.command_args(&["events", "--", "--speak"], &[])
			.unwrap();
		assert_eq!(args, ["--speak"]);
		let args = workspace
			.command_args(&["events", "--", "--no-config"], &[])
			.unwrap();
		assert_eq!(
			args,
			[
				"--server",
				"http://127.0.0.1:8733",
				"--token-file",
				".eddington/reader.token",
				"--allow-insecure-http",
				"--no-config",
			]
		);
	}
}
