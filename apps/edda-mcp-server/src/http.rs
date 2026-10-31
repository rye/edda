//! Opt-in direct TLS or loopback proxy/development backend. Static scope,
//! stateless official transport; no OAuth/discovery or service deployment.
use super::Bridge;
use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use http_body::{Body as HttpBody, Frame, SizeHint};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    net::SocketAddr,
    path::PathBuf,
    pin::Pin,
    sync::Arc,
    task::{Context as TaskContext, Poll},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const MAX_REQUEST: usize = 16384;
const MAX_RESPONSE: usize = 1024 * 1024;
#[derive(Debug, Default, clap::Args)]
pub struct Options {
    /// Opt-in HTTP backend; non-loopback requires explicit direct TLS.
    #[arg(long,requires_all=["http_token_file","http_principal_id","http_public_url"])]
    pub http_bind: Option<SocketAddr>,
    #[arg(long, requires = "http_bind")]
    pub http_token_file: Option<PathBuf>,
    /// Fixed configured client identity, never selected by an HTTP caller.
    #[arg(long, requires = "http_bind")]
    pub http_principal_id: Option<String>,
    #[arg(long, requires = "http_bind")]
    pub http_public_url: Option<String>,
    #[arg(
        long,
        requires = "http_bind",
        conflicts_with = "allow_loopback_http_for_development"
    )]
    pub tls_terminated_at_trusted_local_proxy: bool,
    #[arg(long, requires = "http_bind")]
    pub allow_loopback_http_for_development: bool,
    /// Explicit direct HTTPS instead of the proxy or development backend.
    #[arg(long,requires_all=["http_bind","http_tls_cert_file","http_tls_key_file"],conflicts_with_all=["tls_terminated_at_trusted_local_proxy","allow_loopback_http_for_development"])]
    pub direct_tls: bool,
    #[arg(long, requires = "direct_tls")]
    pub http_tls_cert_file: Option<PathBuf>,
    #[arg(long, requires = "direct_tls")]
    pub http_tls_key_file: Option<PathBuf>,
    /// Exact origins including a scheme and explicit/default port. No wildcards/null.
    #[arg(long, requires = "http_bind")]
    pub http_allowed_origin: Vec<String>,
}
#[derive(Clone, PartialEq, Eq)]
struct Origin {
    scheme: String,
    host: String,
    port: u16,
}
impl Origin {
    fn parse(text: &str) -> Result<Self> {
        ensure!(text.len() <= 512, "origin exceeds bound");
        let url = reqwest::Url::parse(text)?;
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path() == "/",
            "invalid exact HTTP origin"
        );
        let host = url
            .host_str()
            .context("origin host missing")?
            .to_ascii_lowercase();
        ensure!(
            !host.contains('*') && host.len() <= 253,
            "origin requires an exact bounded host"
        );
        Ok(Self {
            scheme: url.scheme().into(),
            host,
            port: url.port_or_known_default().context("origin port missing")?,
        })
    }
    fn sdk(&self) -> String {
        format!("{}://{}:{}", self.scheme, self.host, self.port)
    }
}
#[derive(Clone)]
pub struct Config {
    bind: SocketAddr,
    _principal: String,
    credential: [u8; 32],
    hosts: Vec<String>,
    origins: Vec<Origin>,
    tls: Option<edda_http::TlsConfig>,
}
fn hash(secret: &str) -> [u8; 32] {
    Sha256::digest(secret.as_bytes()).into()
}
fn equal(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |sum, (a, b)| sum | (a ^ b)) == 0
}
fn loopback(url: &reqwest::Url) -> bool {
    url.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    })
}
pub fn validate_secret_file(path: &std::path::Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        meta.file_type().is_file() && meta.len() <= 4096,
        "HTTP credentials must be bounded regular files"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        ensure!(
            meta.permissions().mode() & 0o077 == 0 && meta.nlink() == 1,
            "HTTP credentials require private, non-linked permissions"
        );
    }
    #[cfg(not(unix))]
    {
        anyhow::bail!("HTTP credential ACL verification requires a native platform proof");
    }
    #[cfg(unix)]
    {
        Ok(())
    }
}
impl Config {
    pub fn load(options: &Options, reader: &str) -> Result<Option<Self>> {
        let Some(bind) = options.http_bind else {
            return Ok(None);
        };
        ensure!(
            bind.ip().is_loopback() || options.direct_tls,
            "MCP cleartext backend must bind to loopback; non-loopback requires explicit direct TLS"
        );
        ensure!(
            usize::from(options.tls_terminated_at_trusted_local_proxy)
                + usize::from(options.allow_loopback_http_for_development)
                + usize::from(options.direct_tls)
                == 1,
            "choose exactly one explicit direct TLS, trusted proxy or isolated loopback mode"
        );
        let tls = if options.direct_tls {
            Some(edda_http::TlsConfig::load(
                options
                    .http_tls_cert_file
                    .as_deref()
                    .context("TLS certificate required")?,
                options
                    .http_tls_key_file
                    .as_deref()
                    .context("TLS private key required")?,
                Duration::from_secs(3),
            )?)
        } else {
            ensure!(
                options.http_tls_cert_file.is_none() && options.http_tls_key_file.is_none(),
                "TLS files require explicit direct TLS mode"
            );
            None
        };
        let principal = options
            .http_principal_id
            .as_deref()
            .context("HTTP principal required")?;
        ensure!(
            !principal.is_empty()
                && principal.len() <= 128
                && principal
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c)),
            "invalid fixed HTTP principal"
        );
        let public_url = options
            .http_public_url
            .as_deref()
            .context("HTTP public URL required")?;
        ensure!(public_url.len() <= 512, "HTTP public URL exceeds bound");
        let url = reqwest::Url::parse(public_url)?;
        ensure!(
            url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path() == "/mcp",
            "public MCP URL must be a credential-free /mcp endpoint"
        );
        ensure!(
            if options.allow_loopback_http_for_development {
                url.scheme() == "http" && loopback(&url)
            } else {
                url.scheme() == "https"
            },
            "protected MCP requires an HTTPS public URL; development HTTP is loopback-only"
        );
        let host = url
            .host_str()
            .context("public MCP host required")?
            .to_ascii_lowercase();
        ensure!(
            !host.contains('*') && host.len() <= 253,
            "public MCP URL requires an exact host"
        );
        let port = url
            .port_or_known_default()
            .context("public MCP port required")?;
        let mut hosts = vec![format!("{host}:{port}")];
        if (url.scheme() == "https" && port == 443) || (url.scheme() == "http" && port == 80) {
            hosts.push(host);
        }
        ensure!(
            options.http_allowed_origin.len() <= 8,
            "origin allowlist exceeds bound"
        );
        let mut origins = vec![];
        for value in &options.http_allowed_origin {
            let origin = Origin::parse(value)?;
            ensure!(
                origin.scheme == "https"
                    || (options.allow_loopback_http_for_development
                        && loopback(&reqwest::Url::parse(value)?)),
                "non-TLS origin is outside loopback development"
            );
            origins.push(origin);
        }
        let path = options
            .http_token_file
            .as_ref()
            .context("independent HTTP token file required")?;
        validate_secret_file(path)?;
        let mut secret = String::new();
        File::open(path)?.take(4097).read_to_string(&mut secret)?;
        ensure!(secret.len() <= 4096, "HTTP credential exceeds bound");
        let secret = secret.trim();
        ensure!(
            (24..=4096).contains(&secret.len()) && secret.bytes().all(|c| (33..=126).contains(&c)),
            "invalid HTTP credential"
        );
        let config = Self {
            bind,
            _principal: principal.into(),
            credential: hash(secret),
            hosts,
            origins,
            tls,
        };
        config.distinct_from(reader)?;
        Ok(Some(config))
    }
    pub fn distinct_from(&self, secret: &str) -> Result<()> {
        ensure!(
            !equal(&self.credential, &hash(secret)),
            "inbound MCP and upstream credentials must be independent"
        );
        Ok(())
    }
    pub fn upstream(&self, url: &reqwest::Url) -> Result<()> {
        ensure!(
            url.scheme() == "https" || (url.scheme() == "http" && loopback(url)),
            "HTTP MCP upstream plaintext is limited to loopback development"
        );
        Ok(())
    }
    fn headers(&self, headers: &HeaderMap) -> Result<(), StatusCode> {
        if headers.len() > 64
            || headers
                .iter()
                .map(|(k, v)| k.as_str().len() + v.len())
                .sum::<usize>()
                > 16384
        {
            return Err(StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE);
        }
        if headers.get_all(header::HOST).iter().count() != 1 {
            return Err(StatusCode::BAD_REQUEST);
        }
        if headers.get_all(header::ORIGIN).iter().count() > 1 {
            return Err(StatusCode::FORBIDDEN);
        }
        let host = headers
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .ok_or(StatusCode::BAD_REQUEST)?;
        if host.len() > 256 || !self.hosts.iter().any(|v| v.eq_ignore_ascii_case(host)) {
            return Err(StatusCode::FORBIDDEN);
        }
        if let Some(origin) = headers.get(header::ORIGIN) {
            let parsed = origin
                .to_str()
                .ok()
                .and_then(|v| Origin::parse(v).ok())
                .ok_or(StatusCode::FORBIDDEN)?;
            if !self.origins.contains(&parsed) {
                return Err(StatusCode::FORBIDDEN);
            }
        }
        if headers.keys().any(|key| {
            (key.as_str().starts_with("mcp-") && headers.get_all(key).iter().count() != 1)
                || [
                    "x-principal-id",
                    "x-commander-id",
                    "x-namespace",
                    "mcp-principal-id",
                    "mcp-commander-id",
                    "mcp-namespace",
                    "x-forwarded-user",
                    "x-forwarded-authorization",
                    "proxy-authorization",
                    "cookie",
                    "mcp-session-id",
                    "last-event-id",
                ]
                .contains(&key.as_str())
        }) {
            return Err(StatusCode::BAD_REQUEST);
        }
        if headers.get_all(header::AUTHORIZATION).iter().count() != 1 {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let token = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(StatusCode::UNAUTHORIZED)?;
        if !(24..=4096).contains(&token.len())
            || !token.bytes().all(|c| (33..=126).contains(&c))
            || !equal(&hash(token), &self.credential)
        {
            return Err(StatusCode::UNAUTHORIZED);
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Boundary {
    config: Config,
    slots: Arc<Semaphore>,
}
fn rejection(code: StatusCode) -> Response {
    let mut response = code.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    if code == StatusCode::UNAUTHORIZED {
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            "Bearer realm=\"edda-mcp\"".parse().unwrap(),
        );
    }
    response
}
async fn protect(State(state): State<Boundary>, mut request: Request, next: Next) -> Response {
    if request.uri().query().is_some() {
        return rejection(StatusCode::BAD_REQUEST);
    }
    if let Err(code) = state.config.headers(request.headers()) {
        return rejection(code);
    }
    if request.method() != axum::http::Method::POST {
        return rejection(StatusCode::METHOD_NOT_ALLOWED);
    }
    let Ok(permit) = state.slots.clone().try_acquire_owned() else {
        return rejection(StatusCode::TOO_MANY_REQUESTS);
    };
    let (parts, body) = request.into_parts();
    let bytes = match tokio::time::timeout(
        Duration::from_secs(3),
        axum::body::to_bytes(body, MAX_REQUEST),
    )
    .await
    {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => return rejection(StatusCode::PAYLOAD_TOO_LARGE),
        Err(_) => return rejection(StatusCode::REQUEST_TIMEOUT),
    };
    let value = serde_json::from_slice::<serde_json::Value>(&bytes).ok();
    if value.as_ref().is_some_and(|v| {
        [Some(v), v.get("params"), v.pointer("/params/arguments")]
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_object)
            .any(|o| {
                o.keys().any(|k| {
                    [
                        "principal_id",
                        "commander_id",
                        "namespace",
                        "demand_namespace",
                        "access_token",
                        "authorization",
                    ]
                    .contains(&k.as_str())
                })
            })
    }) {
        return rejection(StatusCode::BAD_REQUEST);
    }
    let wait = value
        .is_some_and(|v| v["method"] == "tools/call" && v["params"]["name"] == "wait_for_events");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(if wait { 25 } else { 11 });
    request = Request::from_parts(parts, Body::from(bytes));
    let mut response = match tokio::time::timeout_at(deadline, next.run(request)).await {
        Ok(response) => response,
        Err(_) => return rejection(StatusCode::GATEWAY_TIMEOUT),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    if response.body().size_hint().lower() > MAX_RESPONSE as u64 {
        return rejection(StatusCode::BAD_GATEWAY);
    }
    let (parts, body) = response.into_parts();
    Response::from_parts(
        parts,
        Body::new(BoundedBody {
            inner: body,
            permit: Some(permit),
            deadline: Box::pin(tokio::time::sleep_until(deadline)),
            bytes: 0,
            done: false,
        }),
    )
}

struct BoundedBody {
    inner: Body,
    permit: Option<OwnedSemaphorePermit>,
    deadline: Pin<Box<tokio::time::Sleep>>,
    bytes: usize,
    done: bool,
}
impl HttpBody for BoundedBody {
    type Data = Bytes;
    type Error = axum::Error;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if self.done {
            return Poll::Ready(None);
        }
        if self.deadline.as_mut().poll(cx).is_ready() {
            self.done = true;
            self.permit.take();
            return Poll::Ready(Some(Err(axum::Error::new(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "MCP response deadline exceeded",
            )))));
        }
        match Pin::new(&mut self.inner).poll_frame(cx) {
            Poll::Ready(Some(Ok(frame))) => {
                self.bytes = self
                    .bytes
                    .saturating_add(frame.data_ref().map_or(0, Bytes::len));
                if self.bytes > MAX_RESPONSE {
                    self.done = true;
                    self.permit.take();
                    Poll::Ready(Some(Err(axum::Error::new(std::io::Error::other(
                        "MCP response exceeds byte bound",
                    )))))
                } else {
                    Poll::Ready(Some(Ok(frame)))
                }
            }
            Poll::Ready(None) => {
                self.done = true;
                self.permit.take();
                Poll::Ready(None)
            }
            Poll::Ready(Some(Err(error))) => {
                self.done = true;
                self.permit.take();
                Poll::Ready(Some(Err(error)))
            }
            Poll::Pending => Poll::Pending,
        }
    }
    fn is_end_stream(&self) -> bool {
        self.done || self.inner.is_end_stream()
    }
    fn size_hint(&self) -> SizeHint {
        let mut hint = self.inner.size_hint();
        hint.set_upper(
            hint.upper()
                .unwrap_or(MAX_RESPONSE as u64)
                .min(MAX_RESPONSE as u64),
        );
        hint
    }
}

fn router(bridge: Bridge, config: Config) -> Router {
    router_with_slots(bridge, config, Arc::new(Semaphore::new(4)))
}
fn router_with_slots(bridge: Bridge, config: Config, slots: Arc<Semaphore>) -> Router {
    let readiness = Readiness {
        bridge: bridge.clone(),
        slots: Arc::new(Semaphore::new(1)),
    };
    let transport_config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_sse_keep_alive(None)
        .with_max_request_body_bytes(MAX_REQUEST)
        .with_allowed_hosts(config.hosts.clone())
        .with_allowed_origins(config.origins.iter().map(Origin::sdk))
        .enforce_origin_validation();
    let service: StreamableHttpService<Bridge, NeverSessionManager> = StreamableHttpService::new(
        move || Ok(bridge.clone()),
        Arc::new(NeverSessionManager::default()),
        transport_config,
    );
    let boundary = Boundary { config, slots };
    Router::new()
        .route_service("/mcp", service)
        .route_layer(middleware::from_fn_with_state(boundary, protect))
        .route(
            "/health/live",
            axum::routing::get(|| async { StatusCode::OK }),
        )
        .route(
            "/health/ready",
            axum::routing::get(move || {
                let readiness = readiness.clone();
                async move { readiness.status().await }
            }),
        )
}

#[derive(Clone)]
struct Readiness {
    bridge: Bridge,
    slots: Arc<Semaphore>,
}
impl Readiness {
    async fn status(&self) -> StatusCode {
        let Ok(_permit) = self.slots.clone().try_acquire_owned() else {
            return StatusCode::SERVICE_UNAVAILABLE;
        };
        // Query readiness is independent of optional demand admission and of
        // private journal availability when public catalog queries are enabled.
        // This probe neither reads private state nor sends a reader credential.
        let result = tokio::time::timeout(Duration::from_secs(1), async {
            if let Some(catalog) = &self.bridge.catalog {
                catalog.ready().await
            } else {
                let response = self
                    .bridge
                    .http
                    .get(self.bridge.base.join("/health/ready")?)
                    .send()
                    .await?;
                ensure!(response.status().is_success(), "upstream not ready");
                Ok(())
            }
        })
        .await;
        if matches!(result, Ok(Ok(()))) {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        }
    }
}
pub async fn serve(bridge: Bridge, config: Config) -> Result<()> {
    ensure!(
        config.bind.ip().is_loopback() || config.tls.is_some(),
        "MCP HTTP backend must remain on loopback"
    );
    let listener = edda_http::bind(
        config.bind,
        edda_http::BindOptions {
            backlog: 16,
            reuse_address_on_unix: true,
        },
    )?;
    if config.tls.is_some() {
        eprintln!(
            "edda_mcp_https_backend_listening={}",
            listener.local_addr()?
        );
    } else {
        eprintln!(
            "edda_mcp_http_loopback_backend_listening={}",
            listener.local_addr()?
        );
    }
    let tls = config.tls.clone();
    let app = router(bridge, config);
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    let serving = edda_http::serve_transport(
        listener,
        app,
        edda_http::Limits {
            connections: 8,
            header_timeout: Duration::from_secs(3),
            header_buffer_bytes: 32768,
            // Preserve the pinned Hyper default and its parser allocation.
            max_headers: None,
            keep_alive: false,
            connection_lifetime: Some(Duration::from_secs(30)),
            overload_backoff: Duration::from_millis(25),
            shutdown: edda_http::Shutdown::Abort,
        },
        shutdown,
        tls,
    );
    tokio::pin!(serving);
    tokio::select! {
        result = &mut serving => result,
        _ = tokio::signal::ctrl_c() => {
            let _ = stop.send(true);
            serving.await
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use axum::http::Request as HttpRequest;
    use serde_json::{Value, json};
    use tower::ServiceExt;
    const TOKEN: &str = "synthetic-http-audience-token-0001";
    const READER: &str = "synthetic-private-reader-token-0002";
    struct Owned(PathBuf);
    impl Owned {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("edda-mcp-http-{}", uuid::Uuid::new_v4()));
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&root).unwrap();
            Self(root)
        }
        fn token(&self) -> PathBuf {
            let path = self.0.join("http-token");
            let mut options = std::fs::OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            use std::io::Write;
            options
                .open(&path)
                .unwrap()
                .write_all(TOKEN.as_bytes())
                .unwrap();
            path
        }
    }
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn options(path: PathBuf, address: SocketAddr) -> Options {
        Options {
            http_bind: Some(address),
            http_token_file: Some(path),
            http_principal_id: Some("configured-principal".into()),
            http_public_url: Some(format!("http://{address}/mcp")),
            allow_loopback_http_for_development: true,
            ..Default::default()
        }
    }
    fn bridge(base: &str) -> Bridge {
        Bridge {
            base: reqwest::Url::parse(base).unwrap(),
            token: Arc::new(READER.into()),
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            slots: Arc::new(Semaphore::new(2)),
            catalog: None,
            hydration: None,
        }
    }
    fn request(body: &str) -> HttpRequest<Body> {
        HttpRequest::post("/mcp")
            .header(header::HOST, "127.0.0.1:9876")
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-03-26")
            .body(Body::from(body.to_owned()))
            .unwrap()
    }
    #[test]
    fn credential_files_refuse_public_permissions_hardlinks_and_symlinks() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = Owned::new();
        let token = root.token();
        validate_secret_file(&token)?;
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644))?;
        ensure!(validate_secret_file(&token).is_err());
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600))?;
        let link = root.0.join("hardlink");
        std::fs::hard_link(&token, &link)?;
        ensure!(validate_secret_file(&token).is_err());
        std::fs::remove_file(link)?;
        let link = root.0.join("symlink");
        symlink(&token, &link)?;
        ensure!(validate_secret_file(&link).is_err());
        validate_secret_file(&token)?;
        Ok(())
    }
    #[test]
    fn configuration_requires_explicit_loopback_tls_boundary_and_distinct_private_token() {
        let root = Owned::new();
        let mut opts = options(root.token(), "127.0.0.1:9876".parse().unwrap());
        assert!(Config::load(&Options::default(), READER).unwrap().is_none());
        let config = Config::load(&opts, READER).unwrap().unwrap();
        assert!(config.distinct_from(TOKEN).is_err());
        assert!(Config::load(&opts, TOKEN).is_err());
        opts.http_bind = Some("0.0.0.0:9876".parse().unwrap());
        assert!(Config::load(&opts, READER).is_err());
        opts.http_bind = Some("127.0.0.1:9876".parse().unwrap());
        opts.allow_loopback_http_for_development = false;
        assert!(Config::load(&opts, READER).is_err());
        opts.tls_terminated_at_trusted_local_proxy = true;
        assert!(Config::load(&opts, READER).is_err());
        opts.http_public_url = Some("https://edda.example/mcp".into());
        assert!(Config::load(&opts, READER).is_ok());
        opts.http_allowed_origin = vec!["https://*.example".into()];
        assert!(Config::load(&opts, READER).is_err());
        opts.http_allowed_origin = vec!["https://client.example:8443".into()];
        let config = Config::load(&opts, READER).unwrap().unwrap();
        let mut headers = request("{}").into_parts().0.headers;
        headers.insert(header::HOST, "edda.example".parse().unwrap());
        headers.insert(
            header::ORIGIN,
            "https://client.example:8443".parse().unwrap(),
        );
        assert!(config.headers(&headers).is_ok());
        headers.insert(header::ORIGIN, "https://client.example".parse().unwrap());
        assert_eq!(config.headers(&headers), Err(StatusCode::FORBIDDEN));
        opts.http_bind = Some("[::1]:9876".parse().unwrap());
        opts.http_public_url = Some("http://[::1]:9876/mcp".into());
        opts.allow_loopback_http_for_development = true;
        opts.tls_terminated_at_trusted_local_proxy = false;
        opts.http_allowed_origin.clear();
        let config = Config::load(&opts, READER).unwrap().unwrap();
        headers.insert(header::HOST, "[::1]:9876".parse().unwrap());
        headers.remove(header::ORIGIN);
        assert!(config.headers(&headers).is_ok());
    }
    #[tokio::test]
    async fn exact_https_origin_uses_the_default_port_through_the_sdk() -> Result<()> {
        let root = Owned::new();
        let mut opts = options(root.token(), "127.0.0.1:9876".parse()?);
        opts.http_allowed_origin = vec!["https://client.example".into()];
        let config = Config::load(&opts, READER)?.unwrap();
        let app = router(bridge("http://127.0.0.1:1"), config);
        for origin in ["https://client.example", "https://client.example:443"] {
            let mut req = request(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
            req.headers_mut().insert(header::ORIGIN, origin.parse()?);
            ensure!(app.clone().oneshot(req).await?.status() == StatusCode::OK);
        }
        let mut req = request(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
        req.headers_mut()
            .insert(header::ORIGIN, "https://client.example:444".parse()?);
        ensure!(app.oneshot(req).await?.status() == StatusCode::FORBIDDEN);
        Ok(())
    }

    #[tokio::test]
    async fn readiness_has_a_separate_bounded_probe_and_releases_it_after_timeout() -> Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let available = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let state = available.clone();
        let server = tokio::spawn(async move {
            let app = Router::new().route(
                "/health/ready",
                axum::routing::get(move |headers: HeaderMap| {
                    let state = state.clone();
                    async move {
                        assert!(!headers.contains_key(header::AUTHORIZATION));
                        if !state.load(std::sync::atomic::Ordering::SeqCst) {
                            std::future::pending::<()>().await;
                        }
                        StatusCode::OK
                    }
                }),
            );
            axum::serve(listener, app).await.unwrap();
        });
        let readiness = Readiness {
            bridge: bridge(&format!("http://{address}")),
            slots: Arc::new(Semaphore::new(1)),
        };
        let occupied = readiness.slots.clone().acquire_owned().await?;
        ensure!(
            tokio::time::timeout(Duration::from_millis(100), readiness.status()).await?
                == StatusCode::SERVICE_UNAVAILABLE
        );
        drop(occupied);
        let began = tokio::time::Instant::now();
        ensure!(readiness.status().await == StatusCode::SERVICE_UNAVAILABLE);
        ensure!(
            began.elapsed() < Duration::from_secs(2) && readiness.slots.available_permits() == 1
        );
        available.store(true, std::sync::atomic::Ordering::SeqCst);
        ensure!(readiness.status().await == StatusCode::OK);
        ensure!(readiness.bridge.slots.available_permits() == 2);
        server.abort();
        let _ = server.await;
        Ok(())
    }

    #[tokio::test]
    async fn stateless_sdk_auth_origin_host_and_input_bounds_are_enforced_before_dispatch()
    -> Result<()> {
        let root = Owned::new();
        let config =
            Config::load(&options(root.token(), "127.0.0.1:9876".parse()?), READER)?.unwrap();
        let app = router(bridge("http://127.0.0.1:1"), config);
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        let response = app.clone().oneshot(request(body)).await?;
        ensure!(response.status() == StatusCode::OK);
        ensure!(
            response.headers()[header::CACHE_CONTROL] == "no-store"
                && !response.headers().contains_key("mcp-session-id")
        );
        let value: Value = serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), MAX_RESPONSE).await?,
        )?;
        ensure!(
            value["result"]["tools"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["name"] == "get_commander_context")),
            "official SDK did not list tools"
        );
        for (name, value, code) in [
            ("authorization", "Bearer invalid", StatusCode::UNAUTHORIZED),
            ("host", "evil.example", StatusCode::FORBIDDEN),
            ("origin", "https://evil.example", StatusCode::FORBIDDEN),
            ("origin", "null", StatusCode::FORBIDDEN),
            ("x-principal-id", "other", StatusCode::BAD_REQUEST),
            ("x-forwarded-user", "other", StatusCode::BAD_REQUEST),
        ] {
            let mut req = request(body);
            req.headers_mut().insert(
                axum::http::HeaderName::from_bytes(name.as_bytes())?,
                value.parse()?,
            );
            ensure!(
                app.clone().oneshot(req).await?.status() == code,
                "invalid {name} passed"
            );
        }
        for name in [header::AUTHORIZATION, header::HOST, header::ORIGIN] {
            let mut req = request(body);
            req.headers_mut().append(name.clone(), "duplicate".parse()?);
            if name == header::ORIGIN {
                req.headers_mut().append(name, "duplicate-two".parse()?);
            }
            ensure!(
                !app.clone().oneshot(req).await?.status().is_success(),
                "multiple security headers passed"
            );
        }
        let mut req = request(body);
        req.headers_mut().remove(header::AUTHORIZATION);
        ensure!(app.clone().oneshot(req).await?.status() == StatusCode::UNAUTHORIZED);
        let mut req = request(body);
        *req.uri_mut() = "/mcp?principal_id=other".parse()?;
        ensure!(app.clone().oneshot(req).await?.status() == StatusCode::BAD_REQUEST);
        let req = request(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_commander_context","arguments":{"commander_id":"other"}}}"#,
        );
        ensure!(app.clone().oneshot(req).await?.status() == StatusCode::BAD_REQUEST);
        ensure!(
            app.oneshot(request(&"x".repeat(MAX_REQUEST + 1)))
                .await?
                .status()
                == StatusCode::PAYLOAD_TOO_LARGE
        );
        Ok(())
    }
    struct PendingBody;
    impl HttpBody for PendingBody {
        type Data = Bytes;
        type Error = std::io::Error;
        fn poll_frame(
            self: Pin<&mut Self>,
            _: &mut TaskContext<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
            Poll::Pending
        }
    }
    struct UnknownSizeBody(Option<Bytes>);
    impl HttpBody for UnknownSizeBody {
        type Data = Bytes;
        type Error = std::io::Error;
        fn poll_frame(
            mut self: Pin<&mut Self>,
            _: &mut TaskContext<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
            Poll::Ready(self.0.take().map(|bytes| Ok(Frame::data(bytes))))
        }
    }
    #[tokio::test]
    async fn response_byte_limit_releases_capacity_even_with_an_unknown_size_hint() -> Result<()> {
        let slots = Arc::new(Semaphore::new(1));
        let mut body = BoundedBody {
            inner: Body::new(UnknownSizeBody(Some(Bytes::from(vec![
                0;
                MAX_RESPONSE + 1
            ])))),
            permit: Some(slots.clone().acquire_owned().await?),
            deadline: Box::pin(tokio::time::sleep(Duration::from_secs(1))),
            bytes: 0,
            done: false,
        };
        let frame = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await;
        ensure!(matches!(frame, Some(Err(_))) && slots.available_permits() == 1);
        ensure!(
            std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx))
                .await
                .is_none()
        );
        Ok(())
    }
    #[tokio::test]
    async fn response_lifecycle_retains_capacity_until_drop_or_deadline() -> Result<()> {
        let root = Owned::new();
        let config =
            Config::load(&options(root.token(), "127.0.0.1:9876".parse()?), READER)?.unwrap();
        let slots = Arc::new(Semaphore::new(4));
        let boundary = Boundary {
            config,
            slots: slots.clone(),
        };
        let app = Router::new()
            .route(
                "/mcp",
                axum::routing::post(|| async { Body::new(PendingBody) }),
            )
            .route_layer(middleware::from_fn_with_state(boundary, protect));
        let mut held = vec![];
        for _ in 0..4 {
            held.push(app.clone().oneshot(request("{}")).await?);
        }
        ensure!(
            slots.available_permits() == 0
                && app.clone().oneshot(request("{}")).await?.status()
                    == StatusCode::TOO_MANY_REQUESTS
        );
        held.pop();
        ensure!(slots.available_permits() == 1);
        drop(held);
        ensure!(slots.available_permits() == 4);
        let permit = slots.clone().acquire_owned().await?;
        let mut body = BoundedBody {
            inner: Body::new(PendingBody),
            permit: Some(permit),
            deadline: Box::pin(tokio::time::sleep(Duration::from_millis(25))),
            bytes: 0,
            done: false,
        };
        let frame = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await;
        ensure!(
            matches!(frame, Some(Err(_))) && slots.available_permits() == 4,
            "deadline did not release body capacity"
        );
        Ok(())
    }
    #[tokio::test]
    async fn disconnected_json_call_releases_bridge_and_http_capacity() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let started = Arc::new(AtomicUsize::new(0));
        let upstream_started = started.clone();
        let upstream=Router::new().route("/v1/commander/context",axum::routing::get(move|headers:HeaderMap|{let started=upstream_started.clone();async move{
            assert_eq!(headers[header::AUTHORIZATION],format!("Bearer {READER}"));
            if started.fetch_add(1,Ordering::SeqCst)<2{std::future::pending::<()>().await;}
            axum::Json(json!({"received_through":7,"processed_through":7,"confirmed_location":null,"transport_gap":false,"warnings":[]}))
        }}));
        let upstream_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let upstream_url = format!("http://{}", upstream_listener.local_addr()?);
        let upstream_task = tokio::spawn(async move {
            axum::serve(upstream_listener, upstream).await.unwrap();
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let root = Owned::new();
        let config = Config::load(&options(root.token(), address), READER)?.unwrap();
        let bridge = bridge(&upstream_url);
        let bridge_slots = bridge.slots.clone();
        let http_slots = Arc::new(Semaphore::new(4));
        let app = router_with_slots(bridge, config, http_slots.clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let url = format!("http://{address}/mcp");
        let client = reqwest::Client::builder()
            .no_proxy()
            .pool_max_idle_per_host(0)
            .build()?;
        let call = |client: reqwest::Client, url: String| async move {
            client.post(url).bearer_auth(TOKEN).header("Accept","application/json, text/event-stream").header("MCP-Protocol-Version","2025-03-26").json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_commander_context","arguments":{}}})).send().await
        };
        let a = tokio::spawn(call(client.clone(), url.clone()));
        let b = tokio::spawn(call(client.clone(), url.clone()));
        tokio::time::timeout(Duration::from_secs(3), async {
            while started.load(Ordering::SeqCst) < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        ensure!(bridge_slots.available_permits() == 0 && http_slots.available_permits() == 2);
        a.abort();
        b.abort();
        let _ = a.await;
        let _ = b.await;
        tokio::time::timeout(Duration::from_secs(3), async {
            while bridge_slots.available_permits() != 2 || http_slots.available_permits() != 4 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .context("disconnected caller retained capacity")?;
        let response = call(client, url).await?.error_for_status()?;
        let value: Value = response.json().await?;
        ensure!(
            value["result"]["isError"] != true,
            "replacement call could not use released capacity"
        );
        task.abort();
        upstream_task.abort();
        Ok(())
    }
}
