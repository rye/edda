//! Serves an [`axum`] router over HTTP/1, with limits on what clients can use up.
//!
//! A server that accepts every connection can be brought down by clients that open many
//! of them, or that send a request very slowly. This crate accepts connections for the
//! Eddington servers (the API, the dashboard and the MCP server), closes those that go
//! beyond the [`Limits`], and ends them in order when the server stops.
//!
//! It handles connections only. The router that you pass in still has to:
//!
//! - check who is asking,
//! - limit the size of a request body and the time that a request may take,
//! - protect work that must be finished. When a connection ends early, the handler of its
//!   request is dropped where it is. Work that must go on belongs in a task of its own.
//!
//! HTTP/2 is not supported. An upgrade of a connection, for example to a WebSocket, is.
//!
//! # Use
//!
//! 1. Open the socket with [`bind`].
//! 2. Make a [`tokio::sync::watch`] channel for the signal to stop.
//! 3. Call [`serve`], or [`serve_transport`] with a [`TlsConfig`] for HTTPS. It returns
//!    when the server has stopped.
//! 4. To stop, send `true`, or drop the sender. [`Shutdown`] says what happens to the
//!    connections that are open then.
//!
//! ```
//! use axum::{Router, routing::get};
//! use edd_http::{BindOptions, Limits, Shutdown};
//! use std::time::Duration;
//! use tokio::sync::watch;
//!
//! const LIMITS: Limits = Limits {
//!     connections: 32,
//!     header_timeout: Duration::from_secs(3),
//!     header_buffer_bytes: 32 * 1024,
//!     max_headers: Some(64),
//!     keep_alive: false,
//!     connection_lifetime: None,
//!     overload_backoff: Duration::from_millis(25),
//!     shutdown: Shutdown::Graceful(Duration::from_secs(5)),
//! };
//!
//! async fn run(shutdown: watch::Receiver<bool>) -> anyhow::Result<()> {
//!     let options = BindOptions { backlog: 16, reuse_address_on_unix: true };
//!     let listener = edd_http::bind("127.0.0.1:8080".parse()?, options)?;
//!     let app = Router::new().route("/health", get(|| async { "ok" }));
//!     edd_http::serve(listener, app, LIMITS, shutdown).await
//! }
//!
//! LIMITS.validate()?;
//! # Ok::<(), anyhow::Error>(())
//! ```
use anyhow::{Result, ensure};
use axum::{
	Router,
	extract::ConnectInfo,
	http::{HeaderValue, StatusCode, header},
	middleware::map_response,
	response::Response,
};
use hyper::{
	Request,
	body::Incoming,
	rt::{Read, ReadBufCursor, Write},
	service::{Service, service_fn},
};
use hyper_util::rt::TokioIo;
use std::{
	io::{self, IoSlice},
	net::SocketAddr,
	pin::Pin,
	sync::Arc,
	task::{Context, Poll},
	time::Duration,
};
use tokio::{
	io::{AsyncRead, AsyncWrite},
	net::{TcpListener, TcpSocket, TcpStream},
	sync::{OwnedSemaphorePermit, Semaphore, oneshot, watch},
	time::{Instant, timeout_at},
};
mod tls;
pub use tls::TlsConfig;

/// How [`bind`] opens the listening socket.
#[derive(Clone, Copy, Debug)]
pub struct BindOptions {
	/// How many new connections may wait until the server accepts them: 1 to 65535.
	///
	/// The operating system keeps this queue, and can use a lower limit. These connections
	/// are not counted in [`Limits::connections`] yet.
	pub backlog: u32,
	/// Whether a restarted server can take its address back at once (`SO_REUSEADDR`).
	///
	/// If false, binding can fail for a while after the previous server stopped, because
	/// the system still remembers that server's connections. This has an effect on Unix
	/// only. On Windows, the option of the same name would let two servers share an address.
	pub reuse_address_on_unix: bool,
}
/// Opens a socket that listens on an address, for [`serve`] or [`serve_transport`].
///
/// With port 0 the system chooses a free port. `local_addr` of the listener tells which.
/// Clients can connect from now on, but nobody answers them until the listener is served.
///
/// # Errors
/// Returns an error if the backlog is not in its range, or if the system refuses the
/// address, for example because another program uses the port.
///
/// # Panics
/// Panics outside of a Tokio runtime with I/O enabled.
pub fn bind(address: SocketAddr, options: BindOptions) -> Result<TcpListener> {
	ensure!(
		(1..=65535).contains(&options.backlog),
		"HTTP backlog must be explicitly bounded"
	);
	let socket = if address.is_ipv4() {
		TcpSocket::new_v4()?
	} else {
		TcpSocket::new_v6()?
	};
	#[cfg(unix)]
	socket.set_reuseaddr(options.reuse_address_on_unix)?;
	socket.bind(address)?;
	Ok(socket.listen(options.backlog)?)
}

/// What happens to open connections when the server is told to stop.
///
/// Either way the server accepts no new connections from then on, and drops those that are
/// still in the TLS handshake.
#[derive(Clone, Copy, Debug)]
pub enum Shutdown {
	/// Closes all connections at once, also in the middle of a response.
	///
	/// A connection that was upgraded is not closed. It belongs to the task that the
	/// handler started for it.
	Abort,
	/// Lets each connection finish the request that it is working on, but no longer than
	/// this time: more than zero and at most 60 seconds.
	///
	/// Idle connections close at once. After the time, unfinished ones are closed. An
	/// upgraded connection is waited for just as long, but then left to its own task. An
	/// endless response, such as an event stream, uses up the whole time unless its handler
	/// ends it.
	Graceful(Duration),
}
/// How much the clients of a server can use at the same time, and for how long.
///
/// [`serve`] refuses to start with values outside of the ranges given here. Check them
/// earlier with [`Limits::validate`].
#[derive(Clone, Copy, Debug)]
pub struct Limits {
	/// The most connections that can be open at the same time: 1 to 1024.
	///
	/// Each open connection counts, whether it is in the TLS handshake, has not sent a
	/// request yet, receives a long response, or was upgraded. When all are in use, the
	/// server closes a new one without an answer.
	pub connections: usize,
	/// How long a client may take to send the headers of a request: more than zero and at
	/// most 60 seconds.
	///
	/// The time runs from when the server is ready for a request, so it also limits how
	/// long a kept-alive connection can be idle. After it, the server closes the
	/// connection. It does not limit the body or the response.
	pub header_timeout: Duration,
	/// The size of the buffer that a connection reads into: 8 KiB to 1 MiB.
	///
	/// The request line and all headers must fit in it. Otherwise the client gets status
	/// 431. A body can be larger, because it is read in parts.
	pub header_buffer_bytes: usize,
	/// The most headers of a request, 1 to 1024, or `None` for Hyper's default of 100.
	///
	/// A client that sends more gets status 431. `None` is a little faster, because Hyper
	/// then needs no heap memory for the headers.
	pub max_headers: Option<usize>,
	/// Whether a client can send another request on the same connection.
	///
	/// If false, every response says `Connection: close`, and the connection ends after it.
	/// A response that upgrades the connection is the exception.
	pub keep_alive: bool,
	/// The longest that a connection can stay open, counted from when it was accepted, or
	/// `None` for no limit. More than zero and at most 24 hours.
	///
	/// The connection is then closed, even in the middle of a response, so use `None` for a
	/// server with event streams. It does not end a connection that was upgraded.
	pub connection_lifetime: Option<Duration>,
	/// How long the server waits after it closed a connection because all
	/// [`connections`](Self::connections) were in use: at most 1 second, and zero for no
	/// wait.
	///
	/// This keeps a flood of clients from using up the processor. In this time the server
	/// goes on with the open connections, but accepts no new ones and does not notice the
	/// signal to stop.
	pub overload_backoff: Duration,
	/// What happens to open connections when the server is told to stop.
	pub shutdown: Shutdown,
}
impl Limits {
	/// Checks that each limit is in the range that its field describes.
	///
	/// [`serve`] does this too. Call it to find a mistake before the socket is open.
	///
	/// # Errors
	/// Returns an error if one is not. The message does not say which.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			(1..=1024).contains(&self.connections)
				&& (8192..=1_048_576).contains(&self.header_buffer_bytes)
				&& self.max_headers.is_none_or(|n| (1..=1024).contains(&n))
				&& !self.header_timeout.is_zero()
				&& self.header_timeout <= Duration::from_secs(60)
				&& self
					.connection_lifetime
					.is_none_or(|t| !t.is_zero() && t <= Duration::from_hours(24))
				&& self.overload_backoff <= Duration::from_secs(1)
				&& match self.shutdown {
					Shutdown::Abort => true,
					Shutdown::Graceful(t) => !t.is_zero() && t <= Duration::from_secs(60),
				},
			"invalid explicit HTTP connection/header/shutdown bounds"
		);
		Ok(())
	}
}
/// How long to wait after the system refused to accept a connection.
const ACCEPT_RETRY: Duration = Duration::from_secs(1);

/// Decides how to go on when the system did not hand over a new connection.
///
/// None of the reasons is one to end the server. Either the client is already gone, or the
/// system lacks something, such as file handles, that open connections give back when they
/// end. A new attempt fails at once until then, so it has to wait.
async fn after_failed_accept(error: &io::Error) {
	if matches!(
		error.kind(),
		io::ErrorKind::ConnectionRefused
			| io::ErrorKind::ConnectionAborted
			| io::ErrorKind::ConnectionReset
	) {
		return;
	}
	eprintln!(
		"Can't accept a connection: {error}. Trying again in {} s.",
		ACCEPT_RETRY.as_secs()
	);
	tokio::time::sleep(ACCEPT_RETRY).await;
}
/// Serves a router over HTTP until it is told to stop, within limits on connections.
///
/// It stops when `shutdown` is `true` or its sender is dropped. Then it closes the listener
/// and treats the open connections as [`Limits::shutdown`] says. It returns when they have
/// ended. If `shutdown` is `true` from the beginning, it serves nothing.
///
/// Each request has the address at the other end of its connection as
/// [`ConnectInfo<SocketAddr>`]. Behind a proxy that is the address of the proxy.
///
/// Dropping the future closes the listener and the connections at once, apart from those
/// that were upgraded.
///
/// If the system can't accept a connection, for example because too many files are open,
/// the server writes that to standard error and tries again after a second. The open
/// connections go on. In that second it does not notice the signal to stop.
///
/// # Errors
/// Returns an error for invalid limits, before it accepts anything. Nothing after that is
/// an error. A mistake of one client only ends the connection of that client.
pub async fn serve(
	listener: TcpListener,
	app: Router,
	limits: Limits,
	shutdown: watch::Receiver<bool>,
) -> Result<()> {
	serve_transport(listener, app, limits, shutdown, None).await
}
/// Like [`serve`], but over HTTPS if `tls` is given.
///
/// The listener then answers HTTPS only. A client whose handshake fails or takes too long
/// is disconnected, without an error or a log entry. An unfinished handshake counts as one
/// of the [`Limits::connections`].
///
/// # Errors
/// Returns the same errors as [`serve`].
pub async fn serve_transport(
	listener: TcpListener,
	app: Router,
	limits: Limits,
	mut shutdown: watch::Receiver<bool>,
	tls: Option<TlsConfig>,
) -> Result<()> {
	limits.validate()?;
	let app = if limits.keep_alive {
		app
	} else {
		// Disabling Hyper's keep-alive flag would also append "close" to
		// the Connection header of a successful upgrade.
		app.layer(map_response(|mut response: Response| async {
			if response.status() != StatusCode::SWITCHING_PROTOCOLS {
				response
					.headers_mut()
					.insert(header::CONNECTION, HeaderValue::from_static("close"));
			}
			response
		}))
	};
	let slots = Arc::new(Semaphore::new(limits.connections));
	let mut connections = tokio::task::JoinSet::new();
	loop {
		while connections.try_join_next().is_some() {}
		if *shutdown.borrow() {
			break;
		}
		let accepted = tokio::select! {
			changed = shutdown.changed() => {
				if changed.is_err() {
					break;
				}
				continue;
			}
			Some(_) = connections.join_next(), if !connections.is_empty() => continue,
			accepted = listener.accept() => accepted,
		};
		let (stream, peer) = match accepted {
			Ok(connection) => connection,
			Err(error) => {
				after_failed_accept(&error).await;
				continue;
			}
		};
		let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else {
			drop(stream);
			tokio::time::sleep(limits.overload_backoff).await;
			continue;
		};
		let timing = Timing {
			shutdown: shutdown.clone(),
			deadline: limits.connection_lifetime.map(|time| Instant::now() + time),
		};
		let client = (app.clone(), peer);
		connections.spawn(serve_client(
			stream,
			tls.clone(),
			slot,
			client,
			limits,
			timing,
		));
	}
	drop(listener);
	if matches!(limits.shutdown, Shutdown::Abort) {
		connections.abort_all();
	}
	while connections.join_next().await.is_some() {}
	Ok(())
}

/// What can end a connection before it is done.
struct Timing {
	shutdown: watch::Receiver<bool>,
	/// When [`Limits::connection_lifetime`] is over.
	deadline: Option<Instant>,
}
impl Timing {
	/// The end of a time that starts now, or the deadline if that is earlier.
	fn end_of(&self, time: Duration) -> Instant {
		let end = Instant::now() + time;
		self.deadline.map_or(end, |deadline| deadline.min(end))
	}

	/// Waits until the server is told to stop.
	async fn stopping(&mut self) {
		while !*self.shutdown.borrow() {
			if self.shutdown.changed().await.is_err() {
				break;
			}
		}
	}
}

/// Finishes some work, or drops it at the deadline if there is one.
async fn before(deadline: Option<Instant>, work: impl Future) {
	if let Some(deadline) = deadline {
		let _ = timeout_at(deadline, work).await;
	} else {
		work.await;
	}
}

async fn serve_client(
	stream: TcpStream,
	tls: Option<TlsConfig>,
	slot: OwnedSemaphorePermit,
	client: (Router, SocketAddr),
	limits: Limits,
	mut timing: Timing,
) {
	let Some(tls) = tls else {
		return serve_stream(stream, slot, client, limits, timing).await;
	};
	let until = timing.end_of(tls.handshake_timeout);
	let handshake = tokio::select! {
		result = timeout_at(until, tls.acceptor.accept(stream)) => result,
		() = timing.stopping() => return,
	};
	if let Ok(Ok(stream)) = handshake {
		serve_stream(stream, slot, client, limits, timing).await;
	}
}

async fn serve_stream(
	stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
	slot: OwnedSemaphorePermit,
	client: (Router, SocketAddr),
	limits: Limits,
	mut timing: Timing,
) {
	let (closed, mut transport_closed) = oneshot::channel();
	let io = ConnectionIo {
		io: TokioIo::new(stream),
		_slot: slot,
		_closed: closed,
	};
	drive_http(io, client, limits, &mut timing).await;
	// The HTTP driver returns after handing off an upgrade. The I/O keeps
	// its physical slot, and graceful shutdown waits for the upgraded owner.
	if let Shutdown::Graceful(drain) = limits.shutdown {
		tokio::select! {
			_ = &mut transport_closed => {}
			() = timing.stopping() => {
				let _ = timeout_at(timing.end_of(drain), transport_closed).await;
			}
		}
	}
}

async fn drive_http(
	io: impl Read + Write + Unpin + Send + 'static,
	(app, peer): (Router, SocketAddr),
	limits: Limits,
	timing: &mut Timing,
) {
	let app = hyper_util::service::TowerToHyperService::new(app);
	let service = service_fn(move |mut request: Request<Incoming>| {
		request.extensions_mut().insert(ConnectInfo(peer));
		app.call(request)
	});
	let mut builder = hyper::server::conn::http1::Builder::new();
	builder
		.timer(hyper_util::rt::TokioTimer::new())
		.header_read_timeout(limits.header_timeout)
		.max_buf_size(limits.header_buffer_bytes);
	if let Some(headers) = limits.max_headers {
		builder.max_headers(headers);
	}
	let connection = builder.serve_connection(io, service).with_upgrades();
	tokio::pin!(connection);
	let Shutdown::Graceful(drain) = limits.shutdown else {
		return before(timing.deadline, connection).await;
	};
	tokio::select! {
		() = before(timing.deadline, connection.as_mut()) => {}
		() = timing.stopping() => {
			connection.as_mut().graceful_shutdown();
			let _ = timeout_at(timing.end_of(drain), connection).await;
		}
	}
}

struct ConnectionIo<I> {
	io: TokioIo<I>,
	_slot: OwnedSemaphorePermit,
	_closed: oneshot::Sender<()>,
}

impl<I: AsyncRead + Unpin> Read for ConnectionIo<I> {
	fn poll_read(
		self: Pin<&mut Self>,
		cx: &mut Context<'_>,
		buf: ReadBufCursor<'_>,
	) -> Poll<io::Result<()>> {
		Pin::new(&mut self.get_mut().io).poll_read(cx, buf)
	}
}

impl<I: AsyncWrite + Unpin> Write for ConnectionIo<I> {
	fn poll_write(
		self: Pin<&mut Self>,
		cx: &mut Context<'_>,
		buf: &[u8],
	) -> Poll<io::Result<usize>> {
		Pin::new(&mut self.get_mut().io).poll_write(cx, buf)
	}

	fn poll_write_vectored(
		self: Pin<&mut Self>,
		cx: &mut Context<'_>,
		bufs: &[IoSlice<'_>],
	) -> Poll<io::Result<usize>> {
		Pin::new(&mut self.get_mut().io).poll_write_vectored(cx, bufs)
	}

	fn is_write_vectored(&self) -> bool {
		self.io.is_write_vectored()
	}

	fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
		Pin::new(&mut self.get_mut().io).poll_flush(cx)
	}

	fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
		Pin::new(&mut self.get_mut().io).poll_shutdown(cx)
	}
}
