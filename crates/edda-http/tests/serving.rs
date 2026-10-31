//! Owned loopback sockets only. No application credentials or durable workers.
use anyhow::{Result, ensure};
use axum::{Router, routing::get};
use edda_http::{BindOptions, Limits, Shutdown};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{Semaphore, mpsc, watch},
    task::JoinHandle,
};

fn limits() -> Limits {
    Limits {
        connections: 2,
        header_timeout: Duration::from_millis(150),
        header_buffer_bytes: 32768,
        max_headers: Some(64),
        keep_alive: false,
        connection_lifetime: None,
        overload_backoff: Duration::from_millis(5),
        shutdown: Shutdown::Graceful(Duration::from_millis(500)),
    }
}
struct Server {
    address: SocketAddr,
    stop: watch::Sender<bool>,
    task: JoinHandle<Result<()>>,
}
impl Server {
    fn start(app: Router, limits: Limits) -> Result<Self> {
        let listener = edda_http::bind(
            "127.0.0.1:0".parse()?,
            BindOptions {
                backlog: 16,
                reuse_address_on_unix: true,
            },
        )?;
        let address = listener.local_addr()?;
        let (stop, shutdown) = watch::channel(false);
        let task = tokio::spawn(edda_http::serve(listener, app, limits, shutdown));
        Ok(Self {
            address,
            stop,
            task,
        })
    }
    async fn stop(&mut self) -> Result<()> {
        self.stop.send(true)?;
        tokio::time::timeout(Duration::from_secs(2), &mut self.task).await???;
        Ok(())
    }
    async fn request(&self, bytes: &[u8]) -> Result<TcpStream> {
        let mut socket = TcpStream::connect(self.address).await?;
        socket.write_all(bytes).await?;
        Ok(socket)
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn response(socket: TcpStream) -> Result<String> {
    let mut bytes = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(2),
        socket.take(65536).read_to_end(&mut bytes),
    )
    .await??;
    ensure!(bytes.len() < 65536, "owned response exceeded bound");
    Ok(String::from_utf8(bytes)?)
}
async fn closed(socket: TcpStream) -> Result<()> {
    let mut bytes = Vec::new();
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        socket.take(65536).read_to_end(&mut bytes),
    )
    .await?;
    // A saturated connection may close before its request bytes are read.
    ensure!(
        result.is_ok()
            || result.as_ref().is_err_and(|e| matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
            )),
        "unexpected socket failure"
    );
    ensure!(
        !bytes.windows(3).any(|b| b == b"200"),
        "closed socket was served"
    );
    Ok(())
}
const GET: &[u8] = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";

#[tokio::test]
async fn physical_slots_survive_inflight_requests_then_recover() -> Result<()> {
    let gate = Arc::new(Semaphore::new(0));
    let (started, mut observed) = mpsc::channel(2);
    let app = Router::new().route(
        "/",
        get({
            let gate = gate.clone();
            move || {
                let gate = gate.clone();
                let started = started.clone();
                async move {
                    started.send(()).await.unwrap();
                    let _permit = gate.acquire().await.unwrap();
                    "held"
                }
            }
        }),
    );
    let mut server = Server::start(app, limits())?;
    let a = server.request(GET).await?;
    let b = server.request(GET).await?;
    for _ in 0..2 {
        tokio::time::timeout(Duration::from_secs(2), observed.recv())
            .await?
            .unwrap();
    }
    closed(server.request(GET).await?).await?;
    gate.add_permits(2);
    ensure!(response(a).await?.starts_with("HTTP/1.1 200"));
    ensure!(response(b).await?.starts_with("HTTP/1.1 200"));
    // Both old tasks finish before the next request is accepted.
    ensure!(
        response(server.request(GET).await?)
            .await?
            .starts_with("HTTP/1.1 200")
    );
    server.stop().await
}

#[tokio::test]
async fn header_deadline_releases_slot_and_header_policy_preserves_hyper_default() -> Result<()> {
    let mut policy = limits();
    policy.connections = 1;
    let app = Router::new().route("/", get(|| async { "ok" }));
    let mut server = Server::start(app.clone(), policy)?;
    let partial = server
        .request(b"GET / HTTP/1.1\r\nHost: localhost\r\nX:")
        .await?;
    let partial_response = response(partial).await?;
    ensure!(partial_response.is_empty() || partial_response.starts_with("HTTP/1.1 408"));
    ensure!(
        response(server.request(GET).await?)
            .await?
            .starts_with("HTTP/1.1 200")
    );
    let mut many = "GET / HTTP/1.1\r\nHost: localhost\r\n".to_string();
    for n in 0..90 {
        many.push_str(&format!("x-{n}: x\r\n"));
    }
    many.push_str("\r\n");
    ensure!(
        response(server.request(many.as_bytes()).await?)
            .await?
            .starts_with("HTTP/1.1 431")
    );
    server.stop().await?;
    policy.max_headers = None;
    let mut default = Server::start(app, policy)?;
    ensure!(
        response(default.request(many.as_bytes()).await?)
            .await?
            .starts_with("HTTP/1.1 200")
    );
    default.stop().await
}

#[tokio::test]
async fn graceful_shutdown_drains_a_response_without_imposing_a_lifetime() -> Result<()> {
    let gate = Arc::new(Semaphore::new(0));
    let (started, mut observed) = mpsc::channel(1);
    let app = Router::new().route(
        "/",
        get({
            let gate = gate.clone();
            move || {
                let gate = gate.clone();
                let started = started.clone();
                async move {
                    started.send(()).await.unwrap();
                    let _permit = gate.acquire().await.unwrap();
                    "drained"
                }
            }
        }),
    );
    let mut policy = limits();
    policy.header_timeout = Duration::from_millis(50);
    let mut server = Server::start(app, policy)?;
    let mut socket = server.request(GET).await?;
    tokio::time::timeout(Duration::from_secs(2), observed.recv())
        .await?
        .unwrap();
    // Header timeout does not become a response lifetime cutoff.
    let mut byte = [0];
    ensure!(
        tokio::time::timeout(Duration::from_millis(120), socket.read(&mut byte))
            .await
            .is_err()
    );
    server.stop.send(true)?;
    ensure!(
        tokio::time::timeout(Duration::from_millis(50), &mut server.task)
            .await
            .is_err()
    );
    gate.add_permits(1);
    ensure!(response(socket).await?.contains("drained"));
    tokio::time::timeout(Duration::from_secs(2), &mut server.task).await???;
    Ok(())
}

#[tokio::test]
async fn finite_lifetime_and_abort_shutdown_drop_unfinished_connections() -> Result<()> {
    let (started, mut observed) = mpsc::channel(2);
    let app = Router::new().route(
        "/",
        get(move || {
            let started = started.clone();
            async move {
                started.send(()).await.unwrap();
                std::future::pending::<&'static str>().await
            }
        }),
    );
    let mut policy = limits();
    policy.connection_lifetime = Some(Duration::from_millis(150));
    policy.shutdown = Shutdown::Abort;
    let mut server = Server::start(app, policy)?;
    let first = server.request(GET).await?;
    tokio::time::timeout(Duration::from_secs(2), observed.recv())
        .await?
        .unwrap();
    closed(first).await?;
    let second = server.request(GET).await?;
    tokio::time::timeout(Duration::from_secs(2), observed.recv())
        .await?
        .unwrap();
    server.stop().await?;
    closed(second).await
}

#[tokio::test]
async fn graceful_shutdown_bounds_an_unfinished_response() -> Result<()> {
    let (started, mut observed) = mpsc::channel(1);
    let app = Router::new().route(
        "/",
        get(move || {
            let started = started.clone();
            async move {
                started.send(()).await.unwrap();
                std::future::pending::<&'static str>().await
            }
        }),
    );
    let mut policy = limits();
    policy.shutdown = Shutdown::Graceful(Duration::from_millis(100));
    let mut server = Server::start(app, policy)?;
    let socket = server.request(GET).await?;
    tokio::time::timeout(Duration::from_secs(2), observed.recv())
        .await?
        .unwrap();
    server.stop().await?;
    closed(socket).await
}

#[tokio::test]
async fn explicit_bounds_and_unix_rebind_preserve_listener_contract() -> Result<()> {
    let mut policy = limits();
    policy.connections = 0;
    ensure!(policy.validate().is_err());
    policy = limits();
    policy.max_headers = Some(0);
    ensure!(policy.validate().is_err());
    policy = limits();
    policy.header_buffer_bytes = 8191;
    ensure!(policy.validate().is_err());
    policy = limits();
    policy.header_timeout = Duration::ZERO;
    ensure!(policy.validate().is_err());
    policy = limits();
    policy.connection_lifetime = Some(Duration::ZERO);
    ensure!(policy.validate().is_err());
    policy = limits();
    policy.shutdown = Shutdown::Graceful(Duration::ZERO);
    ensure!(policy.validate().is_err());
    ensure!(
        edda_http::bind(
            "127.0.0.1:0".parse()?,
            BindOptions {
                backlog: 0,
                reuse_address_on_unix: true
            }
        )
        .is_err()
    );
    #[cfg(unix)]
    {
        let mut server = Server::start(Router::new().route("/", get(|| async { "ok" })), limits())?;
        ensure!(
            response(server.request(GET).await?)
                .await?
                .starts_with("HTTP/1.1 200")
        );
        let address = server.address;
        server.stop().await?;
        let rebound = edda_http::bind(
            address,
            BindOptions {
                backlog: 16,
                reuse_address_on_unix: true,
            },
        )?;
        ensure!(rebound.local_addr()? == address);
    }
    Ok(())
}
