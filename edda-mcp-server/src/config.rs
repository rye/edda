use crate::http;
use clap::Parser;
use std::path::PathBuf;
#[derive(Parser)]
#[command(
	about = "Edda MCP bridge over stdio by default; optional authenticated loopback backend for a trusted TLS proxy",
	after_help = "Use edda-mcp-server preflight [OPTIONS] to check reader dependencies and exit."
)]
pub(crate) struct Args {
	#[command(flatten)]
	pub(crate) http_transport: http::Options,
	#[arg(long, default_value = "http://127.0.0.1:8733")]
	pub(crate) server: String,
	#[arg(long)]
	pub(crate) token_file: PathBuf,
	#[arg(long)]
	pub(crate) allow_insecure_http: bool,
	/// Optional retained public catalog; search reports unavailable when omitted.
	#[arg(long, requires = "catalog_user")]
	pub(crate) catalog_database: Option<String>,
	/// Restricted SELECT-only PostgreSQL login. Owner/admin roles are refused.
	#[arg(long, requires = "catalog_database")]
	pub(crate) catalog_user: Option<String>,
	/// Optional private demand endpoint, authenticated independently of the ingestion API.
	#[arg(long, requires = "demand_token_file")]
	pub(crate) demand_server: Option<String>,
	#[arg(long, requires = "demand_server")]
	pub(crate) demand_token_file: Option<PathBuf>,
	/// Retry-key namespace from trusted configuration; controller credential determines authorization.
	#[arg(long, default_value = "local-mcp")]
	pub(crate) demand_namespace: String,
	#[arg(long)]
	pub(crate) allow_demand_loopback_http: bool,
}
