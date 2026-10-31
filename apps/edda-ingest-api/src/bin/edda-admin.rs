//! Local maintenance only; no database credentials, server startup or stdout secrets.
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Parser)]
#[command(about = "Local Edda credential creation and bounded authenticated private reads")]
struct Args {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Query indexed construction-depot reports without scanning journal files.
    ReadConstruction {
        #[arg(long, default_value = "http://127.0.0.1:8733")]
        server: String,
        #[arg(long, default_value = ".edda/reader.token")]
        token_file: PathBuf,
        #[arg(long, conflicts_with = "station_name")]
        market_id: Option<String>,
        #[arg(long)]
        station_name: Option<String>,
        #[arg(long, default_value="latest", value_parser=["latest","history","sites"])]
        view: String,
        #[arg(long)]
        commodity: Option<String>,
        #[arg(long)]
        remaining_only: bool,
        #[arg(long)]
        changes_only: bool,
        #[arg(long)]
        before_sequence: Option<String>,
        #[arg(long, conflicts_with = "at_time")]
        at_sequence: Option<String>,
        #[arg(long)]
        at_time: Option<String>,
        #[arg(long, default_value_t = 25)]
        limit: usize,
        #[arg(long)]
        allow_insecure_http: bool,
    },
    /// Create an independent OS-random secret file; refuses replacement and never prints its value.
    CreateToken { path: PathBuf },
    /// Explicit private read; credential comes from a bounded local reader file.
    ReadCommander {
        #[arg(long)]
        server: String,
        #[arg(long)]
        token_file: PathBuf,
        #[arg(long, conflicts_with = "opportunities")]
        inventory: bool,
        #[arg(long)]
        opportunities: bool,
        /// Explicit development opt-in; use HTTPS for protected transport.
        #[arg(long)]
        allow_insecure_http: bool,
    },
}
fn create_token(path: &Path) -> Result<Value> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut directory = std::fs::DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        directory.mode(0o700);
    }
    directory
        .create(parent)
        .context("create credential parent directory")?;
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).context("OS random source unavailable")?;
    let mut encoded = String::with_capacity(65);
    for byte in bytes {
        use std::fmt::Write;
        write!(encoded, "{byte:02x}")?;
    }
    encoded.push('\n');
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .context("create new credential file; existing files are never replaced")?;
    file.write_all(encoded.as_bytes())
        .context("write credential file")?;
    file.sync_all().context("sync credential file")?;
    #[cfg(unix)]
    {
        File::open(parent)?
            .sync_all()
            .context("sync credential directory")?;
    }
    Ok(json!({"status":"created","secret_printed":false,"replaced_existing":false}))
}
fn credential(path: &Path) -> Result<String> {
    let file = File::open(path).context("open private-reader credential file")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            file.metadata()?.permissions().mode() & 0o077 == 0,
            "reader credential must not be accessible by group or other users"
        );
    }
    let mut value = String::new();
    file.take(4097)
        .read_to_string(&mut value)
        .context("read credential file")?;
    ensure!(value.len() <= 4096, "credential file exceeds bound");
    let value = value.trim();
    ensure!(
        (24..=4096).contains(&value.len()) && value.bytes().all(|b| b > 32 && b < 127),
        "invalid private-reader credential"
    );
    Ok(value.into())
}
async fn read_commander(
    server: &str,
    token_file: &Path,
    inventory: bool,
    opportunities: bool,
    allow_http: bool,
) -> Result<Value> {
    let endpoint = if inventory {
        "/v1/commander/inventory"
    } else if opportunities {
        "/v1/commander/opportunities"
    } else {
        "/v1/commander/context"
    };
    read_private(server, token_file, allow_http, endpoint, None).await
}
async fn read_private(
    server: &str,
    token_file: &Path,
    allow_http: bool,
    endpoint: &str,
    query: Option<&edda_ingest_api::ConstructionQuery>,
) -> Result<Value> {
    let base = reqwest::Url::parse(server).context("invalid private API URL")?;
    ensure!(
        base.username().is_empty()
            && base.password().is_none()
            && base.query().is_none()
            && base.fragment().is_none(),
        "API URL must exclude credentials, query and fragment"
    );
    ensure!(
        base.scheme() == "https" || (allow_http && base.scheme() == "http"),
        "HTTPS required; explicit development HTTP needs --allow-insecure-http"
    );
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut request = client
        .get(base.join(endpoint)?)
        .bearer_auth(credential(token_file)?);
    if let Some(query) = query {
        request = request.query(query);
    }
    let mut response = request
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("private reader endpoint unavailable"))?;
    ensure!(
        response.status().is_success(),
        "private read returned HTTP {}; response body withheld",
        response.status()
    );
    const LIMIT: usize = 1024 * 1024;
    ensure!(
        response.content_length().is_none_or(|n| n <= LIMIT as u64),
        "private response exceeds bound"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("private response interrupted"))?
    {
        ensure!(
            bytes.len() + chunk.len() <= LIMIT,
            "private response exceeds bound"
        );
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).context("private response is not valid JSON")
}
#[tokio::main]
async fn main() -> Result<()> {
    let value = match Args::parse().command {
        Command::ReadConstruction {
            server,
            token_file,
            market_id,
            station_name,
            view,
            commodity,
            remaining_only,
            changes_only,
            before_sequence,
            at_sequence,
            at_time,
            limit,
            allow_insecure_http,
        } => {
            let query = edda_ingest_api::ConstructionQuery {
                market_id,
                station_name,
                view: Some(view),
                commodity,
                remaining_only,
                changes_only,
                before_sequence,
                at_sequence,
                at_time,
                limit: Some(limit),
            };
            read_private(
                &server,
                &token_file,
                allow_insecure_http,
                "/v1/commander/construction",
                Some(&query),
            )
            .await?
        }
        Command::CreateToken { path } => create_token(&path)?,
        Command::ReadCommander {
            server,
            token_file,
            inventory,
            opportunities,
            allow_insecure_http,
        } => {
            read_commander(
                &server,
                &token_file,
                inventory,
                opportunities,
                allow_insecure_http,
            )
            .await?
        }
    };
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}
