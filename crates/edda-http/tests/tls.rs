#![cfg(unix)]
mod support;
use anyhow::{Result, ensure};
use axum::{Router, routing::get};
use edda_http::{Limits, Shutdown, TlsConfig};
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::watch,
};
fn limits() -> Limits {
    Limits {
        connections: 1,
        header_timeout: Duration::from_millis(200),
        header_buffer_bytes: 32768,
        max_headers: Some(64),
        keep_alive: false,
        connection_lifetime: None,
        overload_backoff: Duration::from_millis(5),
        shutdown: Shutdown::Graceful(Duration::from_millis(100)),
    }
}
#[tokio::test]
async fn tls_requires_real_trust_and_name_and_counts_incomplete_handshakes() -> Result<()> {
    let certs = support::Certificates::new()?;
    let tls = TlsConfig::load(&certs.cert, &certs.key, Duration::from_millis(250))?;
    let listener = edda_http::bind(
        "127.0.0.1:0".parse()?,
        edda_http::BindOptions {
            backlog: 16,
            reuse_address_on_unix: true,
        },
    )?;
    let address = listener.local_addr()?;
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = requests.clone();
    let app = Router::new().route(
        "/",
        get(move || {
            let observed = observed.clone();
            async move {
                observed.fetch_add(1, Ordering::SeqCst);
                "TLS owned fixture"
            }
        }),
    );
    let (stop, shutdown) = watch::channel(false);
    let task = tokio::spawn(edda_http::serve_transport(
        listener,
        app,
        limits(),
        shutdown,
        Some(tls),
    ));
    let url = format!("https://{address}/");
    let default = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    ensure!(default.get(&url).send().await.is_err());
    let wrong = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .add_root_certificate(reqwest::Certificate::from_pem(&fs::read(&certs.ca)?)?)
        .resolve("wrong.invalid", address)
        .build()?;
    ensure!(
        wrong
            .get(format!("https://wrong.invalid:{}/", address.port()))
            .send()
            .await
            .is_err()
    );
    ensure!(requests.load(Ordering::SeqCst) == 0);
    let client = certs.client()?;
    let mut stalled = TcpStream::connect(address).await?;
    stalled.write_all(&[0x16, 0x03]).await?;
    let mut byte = [0];
    ensure!(
        tokio::time::timeout(Duration::from_millis(40), stalled.read(&mut byte))
            .await
            .is_err()
    );
    ensure!(
        client.get(&url).send().await.is_err(),
        "incomplete handshake did not own physical capacity"
    );
    tokio::time::timeout(Duration::from_secs(1), stalled.read(&mut byte)).await??;
    ensure!(
        client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?
            == "TLS owned fixture"
    );
    let mut plain = TcpStream::connect(address).await?;
    plain
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await?;
    let mut bytes = Vec::new();
    let _ = tokio::time::timeout(
        Duration::from_secs(1),
        plain.take(4096).read_to_end(&mut bytes),
    )
    .await?;
    ensure!(!String::from_utf8_lossy(&bytes).contains("HTTP/1.1"));
    stop.send(true)?;
    tokio::time::timeout(Duration::from_secs(2), task).await???;
    ensure!(requests.load(Ordering::SeqCst) == 1);
    Ok(())
}
#[test]
fn certificate_and_key_loading_refuses_unbounded_mismatched_and_unsafe_files() -> Result<()> {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let certs = support::Certificates::new()?;
    let load = || TlsConfig::load(&certs.cert, &certs.key, Duration::from_secs(3));
    ensure!(load().is_ok());
    ensure!(
        TlsConfig::load(
            &certs.cert,
            &certs.root.join("ca-key.pem"),
            Duration::from_secs(3)
        )
        .is_err()
    );
    fs::set_permissions(&certs.key, fs::Permissions::from_mode(0o644))?;
    ensure!(load().is_err());
    fs::set_permissions(&certs.key, fs::Permissions::from_mode(0o600))?;
    let link = certs.root.join("key-link");
    symlink(&certs.key, &link)?;
    ensure!(TlsConfig::load(&certs.cert, &link, Duration::from_secs(3)).is_err());
    fs::remove_file(&link)?;
    fs::hard_link(&certs.key, &link)?;
    ensure!(load().is_err());
    fs::remove_file(&link)?;
    let big = certs.root.join("oversized-key");
    support::write(&big, &vec![b'x'; 65537])?;
    ensure!(TlsConfig::load(&certs.cert, &big, Duration::from_secs(3)).is_err());
    let duplicate = certs.root.join("duplicate-key");
    support::write(&duplicate, &fs::read(&certs.key)?.repeat(2))?;
    ensure!(TlsConfig::load(&certs.cert, &duplicate, Duration::from_secs(3)).is_err());
    let chain = certs.root.join("too-many-certs");
    support::write(&chain, &fs::read(&certs.cert)?.repeat(9))?;
    ensure!(TlsConfig::load(&chain, &certs.key, Duration::from_secs(3)).is_err());
    ensure!(TlsConfig::load(&certs.cert, &certs.key, Duration::ZERO).is_err());
    Ok(())
}
