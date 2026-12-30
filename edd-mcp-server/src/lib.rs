//! The command `eddington mcp`, through which an AI assistant can ask Eddington
//! questions.
//!
//! MCP, the Model Context Protocol, lets a chat program offer **tools** to its language
//! model. This server has tools for the commander's own state, and for markets, systems
//! and routes. The chat program starts it or connects to it, lists the tools, and calls
//! them. The descriptions in that list are the documentation of the tools. They are not
//! repeated here.
//!
//! The server is a bridge and keeps no game data itself. It answers a call from these
//! sources:
//!
//! - the **Eddington API**, with a reader token. It is always needed. It answers the tools
//!   for the commander, and the searches in the large galaxy database, the schema `galaxy`.
//!   This server does not read that database itself.
//! - the **material catalog**, the PostgreSQL schema `edda_catalog`, if `--catalog-database`
//!   and `--catalog-user` are set. It is a smaller store of imported systems. The tools
//!   `search_bodies`, `get_system`, `get_body` and `get_cache_coverage` fail without it.
//!   `find_route_neutron_stars` works without it, and says that it is missing.
//! - the **cache controller**, if `--demand-server` is set. It takes requests for more
//!   detail in the material catalog. A person still has to provide the data.
//!
//! The documentation of the program `eddington` explains the two stores.
//!
//! # Ways to connect
//!
//! | Transport | Set with | Who can connect |
//! |---|---|---|
//! | Standard input and output | the default | the program that started the server |
//! | HTTP | `--http-bind` and the other `--http` options | clients with the token from `--http-token-file` |
//!
//! With the default, standard output has nothing but MCP messages. HTTP listens on this
//! machine only, for a proxy that handles TLS or for development, unless `--direct-tls`
//! and a certificate are set.
//!
//! With standard input and output and `--event-state-dir`, the server can also deliver
//! journal events to webhooks. The chat program subscribes through MCP, and gives the
//! address and a secret that signs the messages. The address must be public and use
//! HTTPS. So data about the commander then leaves this computer. A subscription ends
//! after at most one hour if it is not renewed.
//!
//! Settings come from the command line, the environment and the shared `eddington.toml`.
//! The crate `edd-config` explains their order. `eddington mcp --help` lists the options.
//!
//! The only entry point is [`run_cli`].
mod catalog;
mod catalog_args;
mod commander;
mod config;
mod eddn_events;
mod event_args;
mod event_wait;
mod galaxy_tools;
mod game_file;
mod http;
mod hydration;
mod market_diff;
mod performance;
mod preflight;
mod private_api;
mod private_views;
mod push;
mod route_neutron_stars;
mod search;
mod sse;
mod startup;
mod tools;
mod views;
use edd_reader_client::ReaderToken;
pub use startup::run_cli;
use std::sync::Arc;
use tokio::sync::Semaphore;
use views::subset;
const MAX_HTTP_BYTES: usize = 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
#[derive(Clone)]
struct Bridge {
	base: reqwest::Url,
	token: Arc<ReaderToken>,
	http: reqwest::Client,
	slots: Arc<Semaphore>,
	/// The commander that a call names, or else the configured one.
	commander: commander::Choice,
	catalog: Option<catalog::Catalog>,
	hydration: Option<Arc<hydration::Hydration>>,
	/// Set in the one process that delivers subscribed events.
	push: Option<Arc<push::Push>>,
}

#[cfg(test)]
fn test_token(text: &str) -> Arc<ReaderToken> {
	let directory = tempfile::tempdir().unwrap();
	let path = directory.path().join("token");
	std::fs::write(&path, text).unwrap();
	Arc::new(edd_reader_client::read_token_file(&path).unwrap())
}
