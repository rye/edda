//! The dashboard server: the bundled React pages, the feeds that only it
//! serves, and a proxy to the Rust API for everything else.
mod assets;
mod native;
mod proxy;
mod routes;
mod sessions;
mod settings;

use anyhow::{Context, Result};
use axum::Router;
pub use settings::Settings;
use std::time::Duration;
use tokio::{net::TcpListener, sync::watch};

const LIMITS: edd_http::Limits = edd_http::Limits {
	connections: 512,
	header_timeout: Duration::from_secs(10),
	header_buffer_bytes: 64 * 1024,
	max_headers: None,
	keep_alive: true,
	connection_lifetime: None,
	overload_backoff: Duration::from_millis(10),
	shutdown: edd_http::Shutdown::Graceful(Duration::from_secs(5)),
};

impl Settings {
	/// Serves the dashboard until `shutdown` is true or its sender is dropped.
	///
	/// # Errors
	/// Returns an error if the reader credential is invalid, the address cannot
	/// be bound, or the listener fails.
	pub async fn run(
		self,
		shutdown: watch::Receiver<bool>,
		ready: Option<tokio::sync::oneshot::Sender<()>>,
	) -> Result<()> {
		let listener = edd_http::bind(
			self.bind(),
			edd_http::BindOptions {
				backlog: 128,
				reuse_address_on_unix: true,
			},
		)
		.context("cannot bind the dashboard address")?;
		self.serve_ready(listener, shutdown, ready).await
	}

	/// Like [`Settings::run`], on a listener that the caller has bound.
	///
	/// # Errors
	/// Returns an error if the reader credential is invalid or the listener fails.
	pub async fn serve(self, listener: TcpListener, shutdown: watch::Receiver<bool>) -> Result<()> {
		self.serve_ready(listener, shutdown, None).await
	}

	async fn serve_ready(
		self,
		listener: TcpListener,
		shutdown: watch::Receiver<bool>,
		ready: Option<tokio::sync::oneshot::Sender<()>>,
	) -> Result<()> {
		let app = self.router(shutdown.clone())?;
		if let Some(sender) = ready {
			let _ = sender.send(());
		}
		edd_http::serve(listener, app, LIMITS, shutdown).await
	}

	/// The dashboard's routes. Open streams end when `shutdown` does.
	///
	/// # Errors
	/// Returns an error if the reader credential or a connection setting is invalid.
	pub fn router(self, shutdown: watch::Receiver<bool>) -> Result<Router> {
		routes::router(self, shutdown)
	}
}

/// Resolves when shutdown is requested or its sender is gone.
async fn stopped(mut shutdown: watch::Receiver<bool>) {
	let _ = shutdown.wait_for(|stop| *stop).await;
}
