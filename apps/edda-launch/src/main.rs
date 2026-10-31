//! Local process launch only. Configuration carries credential paths, never values.
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use std::{ffi::OsString, path::PathBuf, process::Command};

#[derive(Parser)]
#[command(about = "Launch Edda's local MCP or event client with explicit development defaults")]
struct Args {
    /// Repository root; relative token paths and Cargo execution resolve here.
    #[arg(long, default_value = ".", global = true)]
    workspace: PathBuf,
    /// Launch an already-built companion from this directory instead of Cargo.
    #[arg(long, global = true)]
    bin_dir: Option<PathBuf>,
    #[command(subcommand)]
    client: Client,
}

#[derive(Subcommand)]
enum Client {
    /// MCP JSON-RPC owns stdout; the launcher prints no banner or configuration.
    Mcp {
        /// Additional client arguments, passed literally after the defaults.
        #[arg(last = true, allow_hyphen_values = true)]
        arguments: Vec<OsString>,
    },
    /// Terminal event client; speech remains opt-in through --speak.
    Events {
        #[arg(last = true, allow_hyphen_values = true)]
        arguments: Vec<OsString>,
    },
}

struct Defaults {
    reader_token_file: OsString,
    catalog_database: OsString,
    catalog_user: OsString,
}
impl Defaults {
    fn environment() -> Self {
        Self {
            reader_token_file: std::env::var_os("EDDA_READER_TOKEN_FILE")
                .unwrap_or_else(|| ".edda/reader.token".into()),
            catalog_database: std::env::var_os("EDDA_CATALOG_DATABASE")
                .unwrap_or_else(|| "edda-dev".into()),
            catalog_user: std::env::var_os("EDDA_CATALOG_USER")
                .unwrap_or_else(|| "edda_material_reader".into()),
        }
    }
}

fn command(args: Args, defaults: Defaults) -> Result<Command> {
    let workspace = std::fs::canonicalize(args.workspace).context("resolve Edda workspace")?;
    ensure!(
        workspace.join("Cargo.toml").is_file()
            && workspace.join("apps/edda-mcp-server/Cargo.toml").is_file()
            && workspace
                .join("apps/edda-events-client/Cargo.toml")
                .is_file(),
        "select an Edda workspace containing the companion applications"
    );
    let (package, extra, catalog) = match args.client {
        Client::Mcp { arguments } => ("edda-mcp-server", arguments, true),
        Client::Events { arguments } => ("edda-events-client", arguments, false),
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
    command.current_dir(workspace).args([
        OsString::from("--server"),
        OsString::from("http://127.0.0.1:8733"),
        OsString::from("--token-file"),
        defaults.reader_token_file,
        OsString::from("--allow-insecure-http"),
    ]);
    if catalog {
        command.args([
            OsString::from("--catalog-database"),
            defaults.catalog_database,
            OsString::from("--catalog-user"),
            defaults.catalog_user,
        ]);
    }
    command.args(extra);
    Ok(command)
}

fn main() -> Result<()> {
    let mut command = command(Args::parse(), Defaults::environment())?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec()).context("execute Edda companion")
    }
    #[cfg(not(unix))]
    {
        let status = command.status().context("run Edda companion")?;
        std::process::exit(status.code().unwrap_or(1));
    }
}
