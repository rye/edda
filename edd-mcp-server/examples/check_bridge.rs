//! Explicit read-only maintenance command; never called by the test harness.
#[path = "../tests/support/bridge_check.rs"]
mod bridge_check;
use anyhow::{Result, ensure};
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
	about = "Explicit live MCP handshake, discovery, context read and one bounded event wait; no writes, audio or autonomous subscriptions"
)]
struct Args {
	/// Required explicit opt-in; omitted means exit before opening any credential.
	#[arg(long)]
	live: bool,
	#[arg(long, default_value = "http://127.0.0.1:8733")]
	server: String,
	/// Existing independent private-reader credential; no collector-token fallback.
	#[arg(long)]
	reader_token_file: PathBuf,
	#[arg(long)]
	allow_insecure_http: bool,
	#[arg(long, default_value_t = 5)]
	timeout_seconds: u64,
}
#[tokio::main]
async fn main() -> Result<()> {
	let args = Args::parse();
	ensure!(
		args.live,
		"live access requires explicit --live; synthetic acceptance is cargo test -p edd-mcp-server --test bridge_protocol"
	);
	bridge_check::validate_config(
		&args.server,
		&args.reader_token_file,
		args.allow_insecure_http,
		args.timeout_seconds,
	)?;
	let path = std::env::current_exe()?
		.parent()
		.and_then(std::path::Path::parent)
		.ok_or_else(|| anyhow::anyhow!("cannot locate the Cargo profile directory"))?
		.join(format!("eddington{}", std::env::consts::EXE_SUFFIX));
	let mut binary = tokio::process::Command::new(path);
	binary.arg("mcp");
	let output = bridge_check::read_once(
		binary,
		&args.server,
		&args.reader_token_file,
		args.allow_insecure_http,
		args.timeout_seconds,
	)
	.await?;
	println!("{}", serde_json::to_string(&output)?);
	Ok(())
}
