//! Owned loopback process proof; no live proxy, certificates, configuration or SQL.
#![cfg(unix)]
#[path = "../../../crates/edda-http/tests/support/mod.rs"]
mod certificates;
mod support;
use anyhow::{Context, Result, ensure};
use axum::{Router, http::HeaderMap, routing::get};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    process::{Child, Command},
};

const INBOUND: &str = "synthetic-mcp-inbound-credential-0001";
const READER: &str = "synthetic-upstream-reader-credential-0002";
const PRIVATE: &str = "synthetic-private-field-must-stay-private";

struct Owned(PathBuf);
impl Owned {
    fn new() -> Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let root = std::env::temp_dir().join(format!("edda-http-process-{}", uuid::Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        Ok(Self(root))
    }
    fn file(&self, name: &str) -> Result<fs::File> {
        use std::os::unix::fs::OpenOptionsExt;
        Ok(fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.0.join(name))?)
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}
struct HostileProxy {
    url: String,
    calls: Arc<AtomicUsize>,
    saw_auth: Arc<AtomicBool>,
    _server: Server,
}
impl HostileProxy {
    async fn start() -> Result<Self> {
        let calls = Arc::new(AtomicUsize::new(0));
        let saw_auth = Arc::new(AtomicBool::new(false));
        let recorded = calls.clone();
        let credentials = saw_auth.clone();
        let app = Router::new().fallback(move |headers: HeaderMap| {
            let calls = recorded.clone();
            let credentials = credentials.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                credentials.fetch_or(headers.contains_key("authorization"), Ordering::SeqCst);
                axum::http::StatusCode::BAD_GATEWAY
            }
        });
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        let server = Server(tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        }));
        Ok(Self {
            url,
            calls,
            saw_auth,
            _server: server,
        })
    }
}
fn hostile_proxy_environment(command: &mut Command, proxy: &str) {
    for name in [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        command.env(name, proxy);
    }
    command.env("NO_PROXY", "").env("no_proxy", "");
}
fn request(client: &reqwest::Client, url: &str, body: Value) -> reqwest::RequestBuilder {
    client
        .post(url)
        .bearer_auth(INBOUND)
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-03-26")
        .json(&body)
}
async fn ready(client: &reqwest::Client, url: &str, child: &mut Child) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            ensure!(
                child.try_wait()?.is_none(),
                "MCP child exited before readiness"
            );
            if client
                .get(format!("{url}/health/ready"))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
            {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("owned MCP readiness timeout")?
}

#[tokio::test]
async fn direct_https_keeps_static_bearer_host_origin_and_upstream_scope() -> Result<()> {
    let certs = certificates::Certificates::new()?;
    let upstream=Router::new().route("/health/ready",get(||async{axum::http::StatusCode::OK}))
        .route("/v1/commander/context",get(|headers:HeaderMap|async move {
            assert_eq!(headers["authorization"],format!("Bearer {READER}"));
            axum::Json(json!({"confirmed_location":{"system_address":"42","private":PRIVATE},"private":PRIVATE}))
        }));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_url = format!("http://{}", listener.local_addr()?);
    let _upstream = Server(tokio::spawn(async move {
        axum::serve(listener, upstream).await.unwrap();
    }));
    let reserved = TcpListener::bind("127.0.0.1:0").await?;
    let address = reserved.local_addr()?;
    drop(reserved);
    let base = format!("https://{address}");
    let url = format!("{base}/mcp");
    let inbound = support::TemporaryToken::new(INBOUND)?;
    let reader = support::TemporaryToken::new(READER)?;
    let root = Owned::new()?;
    for existing in [
        "--tls-terminated-at-trusted-local-proxy",
        "--allow-loopback-http-for-development",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_edda-mcp-server"))
            .env_clear()
            .args(["--direct-tls", existing])
            .output()
            .await?;
        ensure!(
            !output.status.success(),
            "TLS mode accepted a conflicting backend contract"
        );
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_edda-mcp-server"))
        .env_clear()
        .args([
            "--server",
            &upstream_url,
            "--allow-insecure-http",
            "--token-file",
        ])
        .arg(&reader.0)
        .args(["--http-bind", &address.to_string(), "--http-token-file"])
        .arg(&inbound.0)
        .args([
            "--http-principal-id",
            "fixed-tls-fixture",
            "--http-public-url",
            &url,
            "--direct-tls",
            "--http-tls-cert-file",
        ])
        .arg(&certs.cert)
        .arg("--http-tls-key-file")
        .arg(&certs.key)
        .args(["--http-allowed-origin", "https://client.example.invalid"])
        .stdin(Stdio::null())
        .stdout(root.file("stdout")?)
        .stderr(root.file("stderr")?)
        .kill_on_drop(true)
        .spawn()?;
    let client = certs.client()?;
    ready(&client, &base, &mut child).await?;
    let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let response = request(&client, &url, list.clone())
        .header("Origin", "https://client.example.invalid")
        .send()
        .await?;
    ensure!(response.status() == 200 && response.headers()["cache-control"] == "no-store");
    ensure!(client.post(&url).json(&list).send().await?.status() == 401);
    for (header, value) in [
        ("Host", "other.example"),
        ("Origin", "https://untrusted.example.invalid"),
    ] {
        ensure!(
            request(&client, &url, list.clone())
                .header(header, value)
                .send()
                .await?
                .status()
                == 403
        );
    }
    let result:Value=request(&client,&url,json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_commander_context","arguments":{}}}))
        .send().await?.error_for_status()?.json().await?;
    ensure!(!result.to_string().contains(PRIVATE) && result["result"]["isError"] != true);
    let untrusted = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    ensure!(
        untrusted
            .get(format!("{base}/health/live"))
            .send()
            .await
            .is_err()
    );
    ensure!(unsafe { libc::kill(i32::try_from(child.id().unwrap())?, libc::SIGINT) } == 0);
    ensure!(
        tokio::time::timeout(Duration::from_secs(3), child.wait())
            .await??
            .success()
    );
    ensure!(fs::read(root.0.join("stdout"))?.is_empty());
    let logs = fs::read_to_string(root.0.join("stderr"))?;
    ensure!(
        logs.len() < 65536
            && !logs.contains(INBOUND)
            && !logs.contains(READER)
            && !logs.contains("PRIVATE KEY")
    );
    Ok(())
}

#[tokio::test]
async fn actual_http_process_authenticates_fixed_scope_and_times_out_incomplete_input() -> Result<()>
{
    let calls = Arc::new(AtomicUsize::new(0));
    let recorded = calls.clone();
    let dependency_ready = Arc::new(AtomicBool::new(true));
    let ready_state = dependency_ready.clone();
    let upstream = Router::new().route("/health/ready", get(move |headers: HeaderMap| {
        let ready = ready_state.clone();
        async move {
            assert!(!headers.contains_key("authorization"));
            if ready.load(Ordering::SeqCst) { axum::http::StatusCode::OK } else { axum::http::StatusCode::SERVICE_UNAVAILABLE }
        }
    })).route("/v1/commander/context", get(move |headers: HeaderMap| {
        let calls = recorded.clone();
        async move {
            assert_eq!(headers["authorization"], format!("Bearer {READER}"));
            calls.fetch_add(1, Ordering::SeqCst);
            axum::Json(json!({"received_through":7,"processed_through":7,"transport_gap":false,"warnings":[],"confirmed_location":{"system_name":"Synthetic System","system_address":"42","sequence":7,"private":PRIVATE},"private":PRIVATE}))
        }
    }));
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_url = format!("http://{}", upstream_listener.local_addr()?);
    let _upstream = Server(tokio::spawn(async move {
        axum::serve(upstream_listener, upstream).await.unwrap();
    }));
    let reserved = TcpListener::bind("127.0.0.1:0").await?;
    let address = reserved.local_addr()?;
    drop(reserved);
    let origin = format!("http://{address}");
    let url = format!("{origin}/mcp");
    let inbound = support::TemporaryToken::new(INBOUND)?;
    let reader = support::TemporaryToken::new(READER)?;
    let root = Owned::new()?;
    let proxy = HostileProxy::start().await?;
    let mut command = Command::new(env!("CARGO_BIN_EXE_edda-mcp-server"));
    command
        .env_clear()
        .args([
            "--server",
            &upstream_url,
            "--allow-insecure-http",
            "--token-file",
        ])
        .arg(&reader.0)
        .args(["--http-bind", &address.to_string(), "--http-token-file"])
        .arg(&inbound.0)
        .args([
            "--http-principal-id",
            "synthetic-configured-principal",
            "--http-public-url",
            &url,
            "--allow-loopback-http-for-development",
            "--http-allowed-origin",
            &origin,
        ])
        .stdin(Stdio::null())
        .stdout(root.file("stdout")?)
        .stderr(root.file("stderr")?)
        .kill_on_drop(true);
    hostile_proxy_environment(&mut command, &proxy.url);
    let mut child = command.spawn()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()?;
    ready(&client, &origin, &mut child).await?;
    let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let response = request(&client, &url, list.clone())
        .header("Origin", &origin)
        .send()
        .await?;
    ensure!(
        response.status() == 200
            && response.headers()["cache-control"] == "no-store"
            && !response.headers().contains_key("mcp-session-id")
    );
    let result: Value = response.json().await?;
    ensure!(
        result["result"]["tools"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|r| r["name"] == "get_commander_context"))
    );
    let modern: Value = client
        .post(&url)
        .bearer_auth(INBOUND)
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2026-07-28")
        .header("Mcp-Method", "tools/list")
        .json(
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/list","params":{"_meta":{
            "io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientInfo":{"name":"owned-http-proof","version":"1"},
            "io.modelcontextprotocol/clientCapabilities":{}}}}),
        )
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        modern["result"]["tools"]
            .as_array()
            .is_some_and(|rows| rows.len() == 10)
    );
    let result: Value = request(&client, &url, json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_commander_context","arguments":{}}})).send().await?.error_for_status()?.json().await?;
    let context: Value = serde_json::from_str(
        result["result"]["content"][0]["text"]
            .as_str()
            .context("MCP text missing")?,
    )?;
    ensure!(
        context["received_through"] == 7
            && context["confirmed_location"]["system_address"] == "42"
            && !result.to_string().contains(PRIVATE)
    );
    ensure!(calls.load(Ordering::SeqCst) == 1);
    ensure!(client.post(&url).json(&list).send().await?.status() == 401);
    for (name, value, expected) in [
        ("Origin", "null", 403),
        ("Origin", "http://127.0.0.1:1", 403),
        ("Host", "other.example", 403),
        ("x-commander-id", "other", 400),
        ("x-forwarded-authorization", "Bearer other", 400),
    ] {
        ensure!(
            request(&client, &url, list.clone())
                .header(name, value)
                .send()
                .await?
                .status()
                .as_u16()
                == expected
        );
    }
    ensure!(
        request(&client, &format!("{url}?namespace=other"), list.clone())
            .send()
            .await?
            .status()
            == 400
    );
    let mut duplicate = reqwest::header::HeaderMap::new();
    duplicate.append("authorization", format!("Bearer {INBOUND}").parse()?);
    duplicate.append("authorization", format!("Bearer {INBOUND}").parse()?);
    ensure!(
        client
            .post(&url)
            .headers(duplicate)
            .json(&list)
            .send()
            .await?
            .status()
            == 401
    );
    // Forwarded routing hints never replace the exact Host or configured credential.
    ensure!(
        request(&client, &url, list)
            .header("x-forwarded-host", "other.example")
            .header("x-forwarded-proto", "https")
            .send()
            .await?
            .status()
            == 200
    );
    dependency_ready.store(false, Ordering::SeqCst);
    ensure!(
        client
            .get(format!("{origin}/health/ready"))
            .send()
            .await?
            .status()
            == 503
    );
    ensure!(
        client
            .get(format!("{origin}/health/live"))
            .send()
            .await?
            .status()
            == 200
    );
    dependency_ready.store(true, Ordering::SeqCst);
    ensure!(
        client
            .get(format!("{origin}/health/ready"))
            .send()
            .await?
            .status()
            == 200
    );
    ensure!(
        calls.load(Ordering::SeqCst) == 1,
        "rejected identity input reached upstream"
    );

    let mut partial = TcpStream::connect(address).await?;
    partial.write_all(b"POST /mcp HTTP/1.1\r\nHost: ").await?;
    let mut upload = TcpStream::connect(address).await?;
    upload.write_all(format!("POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {INBOUND}\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{{").as_bytes()).await?;
    let mut bounded = vec![];
    let mut upload_response = vec![];
    let mut partial = partial.take(4096);
    let mut upload = upload.take(4096);
    let (headers, body) = tokio::join!(
        tokio::time::timeout(Duration::from_secs(5), partial.read_to_end(&mut bounded)),
        tokio::time::timeout(
            Duration::from_secs(5),
            upload.read_to_end(&mut upload_response)
        )
    );
    ensure!(
        headers.is_ok() && bounded.len() < 4096,
        "partial headers retained a socket beyond the configured header timeout"
    );
    ensure!(
        body.is_ok()
            && upload_response.len() < 4096
            && String::from_utf8_lossy(&upload_response).starts_with("HTTP/1.1 408"),
        "incomplete body upload did not expire safely"
    );
    ensure!(
        client
            .get(format!("{origin}/health/ready"))
            .send()
            .await?
            .status()
            == 200
    );
    child.kill().await?;
    let _ = child.wait().await?;
    // A fresh process must reuse its configured endpoint after real requests;
    // waiting for the operating system's TIME_WAIT expiry is not recovery.
    let mut restarted = command.spawn()?;
    ready(&client, &origin, &mut restarted).await?;
    restarted.kill().await?;
    let _ = restarted.wait().await?;
    let stdout = fs::read(root.0.join("stdout"))?;
    let stderr = fs::read_to_string(root.0.join("stderr"))?;
    ensure!(
        stdout.is_empty()
            && stderr.len() <= 4096
            && !stderr.contains(INBOUND)
            && !stderr.contains(READER)
            && !stderr.contains(PRIVATE)
    );
    ensure!(
        proxy.calls.load(Ordering::SeqCst) == 0 && !proxy.saw_auth.load(Ordering::SeqCst),
        "HTTP mode routed through ambient proxy configuration"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit owned PostgreSQL HTTP readiness and dependency recovery proof"]
async fn public_query_readiness_survives_private_outage_and_recovers_after_database_restart()
-> Result<()> {
    let mut cluster = edda_test_support::IsolatedPostgres::start().await?;
    let database = cluster.create_database().await?;
    let mut admin = database.connect().await?;
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    let login = format!("{}_ready", database.name());
    edda_runtime::authorize_login(&mut admin, &login, "reader").await?;
    drop(admin);
    let reserved = TcpListener::bind("127.0.0.1:0").await?;
    let address = reserved.local_addr()?;
    drop(reserved);
    let origin = format!("http://{address}");
    let inbound = support::TemporaryToken::new(INBOUND)?;
    let reader = support::TemporaryToken::new(READER)?;
    let demand = support::TemporaryToken::new("synthetic-offline-demand-credential-0003")?;
    let root = Owned::new()?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_edda-mcp-server"))
        .env_clear()
        .env("PGHOST", cluster.socket_dir())
        .env("PGPORT", database.options().get_port().to_string())
        .args([
            "--server",
            "http://127.0.0.1:1",
            "--allow-insecure-http",
            "--token-file",
        ])
        .arg(&reader.0)
        .args([
            "--catalog-database",
            database.name(),
            "--catalog-user",
            &login,
        ])
        .args([
            "--demand-server",
            "http://127.0.0.1:1",
            "--allow-demand-loopback-http",
            "--demand-token-file",
        ])
        .arg(&demand.0)
        .args(["--http-bind", &address.to_string(), "--http-token-file"])
        .arg(&inbound.0)
        .args([
            "--http-principal-id",
            "synthetic-query-readiness",
            "--http-public-url",
            &format!("{origin}/mcp"),
            "--allow-loopback-http-for-development",
        ])
        .stdin(Stdio::null())
        .stdout(root.file("stdout")?)
        .stderr(root.file("stderr")?)
        .kill_on_drop(true)
        .spawn()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()?;
    ready(&client, &origin, &mut child).await?;
    let query = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_system","arguments":{"system_address":"42"}}});
    let response: Value = request(&client, &format!("{origin}/mcp"), query.clone())
        .send()
        .await?
        .json()
        .await?;
    ensure!(response["result"]["isError"] != true);
    let public: Value = serde_json::from_str(
        response["result"]["content"][0]["text"]
            .as_str()
            .context("public result missing")?,
    )?;
    ensure!(
        public["status"] == "not_found",
        "public lookup failed while private API/demand were offline"
    );
    cluster.stop().await?;
    let began = tokio::time::Instant::now();
    ensure!(
        client
            .get(format!("{origin}/health/ready"))
            .send()
            .await?
            .status()
            == 503
    );
    ensure!(began.elapsed() < Duration::from_secs(2));
    ensure!(
        client
            .get(format!("{origin}/health/live"))
            .send()
            .await?
            .status()
            == 200
    );
    cluster.start_stopped().await?;
    ready(&client, &origin, &mut child).await?;
    let response: Value = request(&client, &format!("{origin}/mcp"), query)
        .send()
        .await?
        .json()
        .await?;
    ensure!(
        response["result"]["isError"] != true,
        "public pool did not recover after owned database restart"
    );
    child.kill().await?;
    let _ = child.wait().await?;
    ensure!(fs::read(root.0.join("stdout"))?.is_empty());
    let stderr = fs::read_to_string(root.0.join("stderr"))?;
    ensure!(stderr.len() <= 8192 && !stderr.contains(INBOUND) && !stderr.contains(READER));
    Ok(())
}

#[tokio::test]
async fn direct_demand_constructor_bypasses_an_effective_hostile_proxy() -> Result<()> {
    const CHILD: &str = "EDDA_OWNED_DIRECT_DEMAND_PROOF";
    if let Ok(endpoint) = std::env::var(CHILD) {
        // An unauthenticated control proves this child's ambient proxy is effective.
        let control = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .build()?
            .get(format!("{endpoint}/proxy-control"))
            .send()
            .await?;
        ensure!(
            control.status() == 502,
            "hostile proxy control did not route"
        );
        let client = edda_cache_client::DemandClient::new_direct(
            &endpoint,
            "synthetic-independent-demand-credential-0003".into(),
            true,
        )?;
        let status = client.status("00000000-0000-0000-0000-000000000001").await;
        ensure!(
            status.status == "not_found",
            "direct constructor failed to reach fixed endpoint"
        );
        return Ok(());
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let recorded = calls.clone();
    let app = Router::new().route(
        "/internal/v1/hydration-demands/{id}",
        get(move |headers: HeaderMap| {
            let calls = recorded.clone();
            async move {
                assert_eq!(
                    headers["authorization"],
                    "Bearer synthetic-independent-demand-credential-0003"
                );
                calls.fetch_add(1, Ordering::SeqCst);
                axum::Json(edda_cache_client::DemandStatus::not_found())
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let _server = Server(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    let proxy = HostileProxy::start().await?;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .env_clear()
        .env(CHILD, endpoint)
        .args([
            "--exact",
            "direct_demand_constructor_bypasses_an_effective_hostile_proxy",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    hostile_proxy_environment(&mut command, &proxy.url);
    let output = tokio::time::timeout(Duration::from_secs(5), command.output()).await??;
    ensure!(
        output.status.success(),
        "owned direct-demand subprocess failed"
    );
    ensure!(output.stdout.len() + output.stderr.len() <= 4096);
    ensure!(
        calls.load(Ordering::SeqCst) == 1
            && proxy.calls.load(Ordering::SeqCst) == 1
            && !proxy.saw_auth.load(Ordering::SeqCst),
        "proxy received a credential or direct demand missed its fixed endpoint"
    );
    Ok(())
}
