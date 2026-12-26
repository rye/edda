//! MCP service composition; transports and application operations have separate owners.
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
