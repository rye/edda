//! The command `eddington ui`: the web server for the Eddington dashboard.
//!
//! A browser talks only to this server. It answers in three ways:
//!
//! - **Pages.** The dashboard is compiled into the program, so it needs no files. This
//!   includes the older dashboard at `/dashboard`.
//! - **Its own feeds.** The points of the galaxy map, and the state of the capture of
//!   public game data (EDDN), come from PostgreSQL if a database is set.
//! - **Everything else** below `/v1/`, and `/health`, goes on to the Eddington API, the
//!   *upstream*, with its answers, event streams and web sockets. Without an upstream
//!   these requests fail.
//!
//! # Who may use it
//!
//! The pages themselves are open to everybody who can reach the server. The data behind
//! them, below `/v1/dashboard/` and for the systems below `/v1/galaxy/`, is protected in
//! one of three ways:
//!
//! - **Accounts**: people sign in with a passkey. The API keeps the accounts, and this
//!   server asks it about each session. Set it with `--accounts`, or with the table
//!   `[edd-ingest-api.accounts]` in the same configuration file.
//! - **Trusted devices**: everybody who can reach the server may do everything. The
//!   server uses its own reader token towards the API. Set it with
//!   `--dashboard-trusted-devices`. It is also the default if there are no accounts and
//!   `--bind` is an address of this machine only, such as `127.0.0.1`.
//! - **Reader token**: the browser sends the API's reader token with each request. This
//!   is the default for other addresses, and with `--no-dashboard-trusted-devices`.
//!
//! **Warning: behind a proxy on the same machine, everybody who reaches the proxy may do
//! everything, unless you set up accounts or use `--no-dashboard-trusted-devices`.** The
//! server then listens on `127.0.0.1`, so without accounts it trusts every device by default.
//! It can't tell that the proxy passes on requests from elsewhere.
//!
//! Other requests below `/v1/` go on to the API with what the browser sent to identify
//! itself. This server does not add its own token, and the API checks them.
//!
//! # Use
//!
//! [`Settings::parse_from`] reads the command line and `eddington.toml`, and
//! [`Settings::run`] serves until it is told to stop. [`Settings::router`] returns only
//! the routes, for a test or for another server. The file `docs/UI-CLI.md` in the
//! repository lists the options.
//!
//! ```
//! use edd_ui::Settings;
//! use tokio::sync::watch;
//!
//! async fn serve_until_ctrl_c(settings: Settings) -> anyhow::Result<()> {
//!     let (stop, stopping) = watch::channel(false);
//!     tokio::spawn(async move {
//!         let _ = tokio::signal::ctrl_c().await;
//!         stop.send_replace(true);
//!     });
//!     settings.run(stopping, None).await
//! }
//!
//! let settings = Settings::parse_from(vec![
//!     "edd-ui".into(),
//!     "--no-config".into(),
//!     "--bind=127.0.0.1:8740".into(),
//!     "--upstream=http://127.0.0.1:8733".into(),
//! ])?;
//! assert_eq!(settings.bind().port(), 8740);
//! assert!(settings.has_upstream());
//! # Ok::<(), anyhow::Error>(())
//! ```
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
	/// Serves the dashboard on its own address until it is told to stop.
	///
	/// It stops when `shutdown` becomes `true` or its sender is dropped. Requests that
	/// are still open then have up to five seconds to end.
	///
	/// `ready` is for a program that starts several servers. It gets a message when the
	/// settings are checked and the address is open. If the start fails, its sender is
	/// dropped without a message.
	///
	/// # Errors
	/// Returns an error if a database setting is invalid, if the address can't be opened,
	/// for example because another program uses it, or if the listener fails. It also
	/// returns one if the file with the reader token is invalid and browsers have to send
	/// that token. For trusted devices the file is read with each request instead.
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

	/// Does the same as [`Settings::run`], on a listener that the caller has opened.
	///
	/// # Errors
	/// The same as for [`Settings::run`], except those about opening the address.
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

	/// The routes of the dashboard, without a server.
	///
	/// Event streams and web sockets through it end when `shutdown` becomes `true` or its
	/// sender is dropped.
	///
	/// # Errors
	/// Returns an error if a database setting or the reader token is invalid. The token is
	/// checked as for [`Settings::run`].
	pub fn router(self, shutdown: watch::Receiver<bool>) -> Result<Router> {
		routes::router(self, shutdown)
	}
}

/// Resolves when shutdown is requested or its sender is gone.
async fn stopped(mut shutdown: watch::Receiver<bool>) {
	let _ = shutdown.wait_for(|stop| *stop).await;
}
