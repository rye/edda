//! Translate the previous launcher syntax and its development defaults in process.
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use edd_config::{
	CATALOG_DATABASE, CATALOG_USER, ConnectionSources, READER_HTTP, READER_SERVER, READER_TOKEN,
};
use std::{ffi::OsString, path::PathBuf};

#[derive(Parser)]
#[command(
	about = "Launch Eddington's local MCP or event client with explicit development defaults"
)]
struct Args {
	/// Repository root; relative token paths and Cargo execution resolve here.
	#[arg(long, default_value = ".", global = true)]
	workspace: PathBuf,
	/// Deprecated, accepted for compatibility. Components now run in process.
	#[arg(long, global = true)]
	bin_dir: Option<PathBuf>,
	/// Configuration file for the companion, relative to the selected workspace.
	#[arg(long, global = true)]
	config: Option<PathBuf>,
	/// Shared profile path relative to the selected workspace.
	#[arg(long, global = true)]
	profile: Option<PathBuf>,
	#[command(subcommand)]
	client: Client,
}

#[derive(Subcommand)]
enum Client {
	/// MCP JSON-RPC owns stdout; the launcher prints no banner or configuration.
	Mcp {
		/// Additional client arguments, passed literally to the companion.
		#[arg(last = true, allow_hyphen_values = true)]
		arguments: Vec<OsString>,
	},
	/// Check MCP reader dependencies without starting a transport.
	McpPreflight {
		#[arg(last = true, allow_hyphen_values = true)]
		arguments: Vec<OsString>,
	},
	/// Terminal event client; speech remains opt-in through --speak.
	Events {
		#[arg(last = true, allow_hyphen_values = true)]
		arguments: Vec<OsString>,
	},
}

fn command(args: Args, env: impl Fn(&str) -> Option<OsString>) -> Result<(PathBuf, Vec<OsString>)> {
	let workspace = std::fs::canonicalize(args.workspace).context("resolve Eddington workspace")?;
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

pub fn requested(args: &[OsString]) -> bool {
	let is_client =
		|arg: &OsString| matches!(arg.to_str(), Some("mcp" | "mcp-preflight" | "events"));
	(args.len() == 1 && is_client(&args[0]))
		|| (args.first().is_some_and(is_client)
			&& args
				.iter()
				.any(|a| a == "--" || a == "--workspace" || a == "--bin-dir"))
		|| (args
			.first()
			.is_some_and(|a| a == "--config" || a.to_string_lossy().starts_with("--config="))
			&& args
				.get(if args[0] == "--config" { 2 } else { 1 })
				.is_some_and(is_client))
}

pub fn translate(input: Vec<OsString>) -> Result<Vec<OsString>> {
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
		assert_eq!(args, [] as [std::ffi::OsString; 0]);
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
