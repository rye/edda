//! Bounded HTTP/1 listener and connection ownership. Applications provide their
//! router, authentication, body policy and durable work/permit lifetimes.
use anyhow::{Result, ensure};
use axum::Router;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{TcpListener, TcpSocket},
    sync::{Semaphore, watch},
};
mod tls;
pub use tls::TlsConfig;

#[derive(Clone, Copy, Debug)]
pub struct BindOptions {
    pub backlog: u32,
    /// Unix supports the existing restart behavior. Other platforms retain
    /// their default: Windows REUSEADDR has different exclusivity semantics.
    pub reuse_address_on_unix: bool,
}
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

#[derive(Clone, Copy, Debug)]
pub enum Shutdown {
    Abort,
    Graceful(Duration),
}
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Includes sockets waiting for headers and open streaming responses.
    pub connections: usize,
    pub header_timeout: Duration,
    pub header_buffer_bytes: usize,
    /// None preserves Hyper's bounded default (100 in the pinned version),
    /// including its stack-based parser allocation. Some sets an exact limit.
    pub max_headers: Option<usize>,
    pub keep_alive: bool,
    /// None permits long-lived responses until the caller's shutdown signal.
    pub connection_lifetime: Option<Duration>,
    pub overload_backoff: Duration,
    pub shutdown: Shutdown,
}
impl Limits {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=1024).contains(&self.connections)
                && (8192..=1048576).contains(&self.header_buffer_bytes)
                && self.max_headers.is_none_or(|n| (1..=1024).contains(&n))
                && !self.header_timeout.is_zero()
                && self.header_timeout <= Duration::from_secs(60)
                && self
                    .connection_lifetime
                    .is_none_or(|t| !t.is_zero() && t <= Duration::from_secs(86400))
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
async fn stopping(shutdown: &mut watch::Receiver<bool>) {
    while !*shutdown.borrow() {
        if shutdown.changed().await.is_err() {
            break;
        }
    }
}
/// One owner accepts sockets and reaps completed tasks before each next accept.
/// Saturation closes the newly accepted socket. The supplied router retains
/// responsibility for request limits and workers surviving HTTP cancellation.
pub async fn serve(
    listener: TcpListener,
    app: Router,
    limits: Limits,
    shutdown: watch::Receiver<bool>,
) -> Result<()> {
    serve_transport(listener, app, limits, shutdown, None).await
}
/// Optional TLS shares physical slots with HTTP, including incomplete handshakes.
/// Application authentication and durable worker ownership stay in the router.
pub async fn serve_transport(
    listener: TcpListener,
    app: Router,
    limits: Limits,
    mut shutdown: watch::Receiver<bool>,
    tls: Option<TlsConfig>,
) -> Result<()> {
    limits.validate()?;
    let slots = Arc::new(Semaphore::new(limits.connections));
    let mut children = tokio::task::JoinSet::new();
    loop {
        while children.try_join_next().is_some() {}
        if *shutdown.borrow() {
            break;
        }
        tokio::select! {
            changed=shutdown.changed()=>{if changed.is_err()||*shutdown.borrow(){break;}}
            Some(_)=children.join_next(),if !children.is_empty()=>{}
            accepted=listener.accept()=>{
                let (stream,_)=accepted?;
                let Ok(permit)=slots.clone().try_acquire_owned()else{drop(stream);tokio::time::sleep(limits.overload_backoff).await;continue;};
                let app=app.clone();
                let tls=tls.clone();
                let mut shutdown=shutdown.clone();
                let deadline=limits.connection_lifetime.map(|d|tokio::time::Instant::now()+d);
                children.spawn(async move {
                    let _permit=permit;
                    if let Some(tls)=tls {
                        let until=tokio::time::Instant::now()+tls.handshake_timeout;
                        let until=deadline.map_or(until,|deadline|deadline.min(until));
                        let handshake=tokio::select! {
                            result=tokio::time::timeout_at(until,tls.acceptor.accept(stream))=>result,
                            _=stopping(&mut shutdown)=>return,
                        };
                        if let Ok(Ok(stream))=handshake {connection(stream,app,limits,shutdown,deadline).await;}
                    } else {
                        connection(stream,app,limits,shutdown,deadline).await;
                    }
                });
            }
        }
    }
    drop(listener);
    if matches!(limits.shutdown, Shutdown::Abort) {
        children.abort_all();
    }
    while children.join_next().await.is_some() {}
    Ok(())
}
async fn connection<I: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    stream: I,
    app: Router,
    limits: Limits,
    mut shutdown: watch::Receiver<bool>,
    deadline: Option<tokio::time::Instant>,
) {
    let service = hyper_util::service::TowerToHyperService::new(app);
    let mut builder = hyper::server::conn::http1::Builder::new();
    builder
        .timer(hyper_util::rt::TokioTimer::new())
        .header_read_timeout(limits.header_timeout)
        .keep_alive(limits.keep_alive)
        .max_buf_size(limits.header_buffer_bytes);
    if let Some(headers) = limits.max_headers {
        builder.max_headers(headers);
    }
    let connection = builder.serve_connection(hyper_util::rt::TokioIo::new(stream), service);
    tokio::pin!(connection);
    match limits.shutdown {
        Shutdown::Abort => {
            if let Some(deadline) = deadline {
                let _ = tokio::time::timeout_at(deadline, &mut connection).await;
            } else {
                let _ = connection.await;
            }
        }
        Shutdown::Graceful(drain) => {
            tokio::select! {
                _=async {if let Some(deadline)=deadline{let _=tokio::time::timeout_at(deadline,&mut connection).await;}else{let _=(&mut connection).await;}}=>{}
                _=stopping(&mut shutdown)=>{
                    connection.as_mut().graceful_shutdown();
                    let until=tokio::time::Instant::now()+drain;
                    let _=tokio::time::timeout_at(deadline.map_or(until,|deadline|deadline.min(until)),&mut connection).await;
                }
            }
        }
    }
}
