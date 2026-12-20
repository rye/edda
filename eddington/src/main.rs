//! Local process launch only. Configuration carries credential paths, never values.
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use edd_config::{
	CATALOG_DATABASE, CATALOG_USER, ConnectionSources, READER_HTTP, READER_SERVER, READER_TOKEN,
};
use std::{ffi::OsString, path::PathBuf, process::Command};

#[derive(Parser)]
#[command(
	about = "Launch Eddington's local MCP or event client with explicit development defaults"
)]
struct Args {
	/// Repository root; relative token paths and Cargo execution resolve here.
	#[arg(long, default_value = ".", global = true)]
	workspace: PathBuf,
	/// Launch an already-built companion from this directory instead of Cargo.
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

fn command(args: Args, env: impl Fn(&str) -> Option<OsString>) -> Result<Command> {
	let workspace = std::fs::canonicalize(args.workspace).context("resolve Eddington workspace")?;
	ensure!(
		workspace.join("Cargo.toml").is_file()
			&& workspace.join("edd-mcp-server/Cargo.toml").is_file()
			&& workspace.join("edd-events-client/Cargo.toml").is_file(),
		"select an Eddington workspace containing the companion applications"
	);
	let preflight = matches!(args.client, Client::McpPreflight { .. });
	let (package, mut extra, catalog) = match args.client {
		Client::Mcp { arguments } | Client::McpPreflight { arguments } => {
			("edd-mcp-server", arguments, true)
		}
		Client::Events { arguments } => ("edd-events-client", arguments, false),
	};
	let mut command = if let Some(directory) = args.bin_dir {
		let directory =
			std::fs::canonicalize(directory).context("resolve companion binary directory")?;
		let binary = directory.join(format!("{package}{}", std::env::consts::EXE_SUFFIX));
		ensure!(
			binary.is_file(),
			"requested companion executable is missing"
		);
		Command::new(binary)
	} else {
		let mut cargo = Command::new("cargo");
		cargo.args(["run", "--quiet", "-p", package, "--"]);
		cargo
	};
	if preflight {
		command.arg("preflight");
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
			command.arg("--server").arg(server);
		}
		if let Some(token) = sources.launch_value(
			&extra,
			READER_TOKEN,
			&env,
			&format!("{}/reader.token", edd_config::state_root(&workspace)),
		) {
			command.arg("--token-file").arg(token);
		}
		if default_http {
			command.arg("--allow-insecure-http");
		}
		if catalog {
			for (binding, default) in [
				(CATALOG_DATABASE, "edda-dev"),
				(CATALOG_USER, "edda_material_reader"),
			] {
				if let Some(value) = sources.launch_value(&extra, binding, &env, default) {
					command.arg(format!("--{}", binding.flag)).arg(value);
				}
			}
		}
	}
	command.current_dir(workspace).args(extra);
	Ok(command)
}

fn main() -> Result<()> {
	let mut command = command(Args::parse(), |key| std::env::var_os(key))?;
	#[cfg(unix)]
	{
		use std::os::unix::process::CommandExt;
		Err(command.exec()).context("execute Eddington companion")
	}
	#[cfg(not(unix))]
	{
		let status = command.status().context("run Eddington companion")?;
		std::process::exit(status.code().unwrap_or(1));
	}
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
			assert_eq!(
				command.get_current_dir(),
				Some(fs::canonicalize(&self.0)?.as_path())
			);
			Ok(command.get_args().skip(5).map(ToOwned::to_owned).collect())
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
