//! Maintenance acceptance uses only generated paths and synthetic HTTP responses.
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode, header},
    routing::get,
};
use serde_json::{Value, json};
use std::{path::PathBuf, process::Command};
struct Temp(PathBuf);
impl Temp {
    fn new() -> Result<Self> {
        let path = std::env::temp_dir().join(format!("edda-admin-{}", uuid::Uuid::new_v4()));
        let mut d = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            d.mode(0o700);
        }
        d.create(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn secret_creation_is_independent_private_durable_and_never_overwrites_or_prints_values()
-> Result<()> {
    let temp = Temp::new()?;
    let mut contents = vec![];
    for name in ["collector", "reader"] {
        let path = temp.0.join("credentials").join(name);
        let result = Command::new(env!("CARGO_BIN_EXE_edda-admin"))
            .arg("create-token")
            .arg(&path)
            .output()?;
        ensure!(result.status.success());
        let secret = std::fs::read_to_string(&path)?;
        ensure!(
            secret.len() == 65
                && secret.ends_with('\n')
                && secret.trim().bytes().all(|b| b.is_ascii_hexdigit())
        );
        ensure!(
            !String::from_utf8_lossy(&result.stdout).contains(secret.trim())
                && !String::from_utf8_lossy(&result.stderr).contains(secret.trim())
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                std::fs::metadata(&path)?.permissions().mode() & 0o777 == 0o600
                    && std::fs::metadata(path.parent().unwrap())?
                        .permissions()
                        .mode()
                        & 0o077
                        == 0
            );
        }
        let denied = Command::new(env!("CARGO_BIN_EXE_edda-admin"))
            .arg("create-token")
            .arg(&path)
            .output()?;
        ensure!(!denied.status.success() && std::fs::read_to_string(&path)? == secret);
        contents.push(secret);
    }
    ensure!(contents[0] != contents[1]);
    Ok(())
}
struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}
const TOKEN: &str = "synthetic-admin-private-reader-credential";
#[tokio::test]
async fn private_read_is_authenticated_bounded_and_never_echoes_failure_bodies_or_follows_redirects()
-> Result<()> {
    use std::io::Write;
    let temp = Temp::new()?;
    let token = temp.0.join("reader");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(&token)?.write_all(TOKEN.as_bytes())?;
    let app = Router::new()
        .route(
            "/v1/commander/context",
            get(|headers: HeaderMap| async move {
                if headers
                    .get(header::AUTHORIZATION)
                    .and_then(|h| h.to_str().ok())
                    == Some(concat!(
                        "Bearer ",
                        "synthetic-admin-private-reader-credential"
                    ))
                {
                    (
                        StatusCode::OK,
                        Json(json!({"confirmed_location":null,"transport_gap":true})),
                    )
                } else {
                    (StatusCode::UNAUTHORIZED, Json(json!({"secret":TOKEN})))
                }
            }),
        )
        .route(
            "/v1/commander/inventory",
            get(|| async {
                (
                    StatusCode::FOUND,
                    [(header::LOCATION, "/should-not-follow")],
                    TOKEN,
                )
            }),
        )
        .route(
            "/v1/commander/opportunities",
            get(|| async { "x".repeat(1024 * 1024 + 1) }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let _server = Server(tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    }));
    let run = |extra: Vec<&str>| {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_edda-admin"));
        command
            .args(["read-commander", "--server", &base, "--token-file"])
            .arg(&token)
            .args(extra);
        command
    };
    let mut secure_only = run(vec![]);
    ensure!(!secure_only.output().await?.status.success());
    let mut good = run(vec!["--allow-insecure-http"]);
    let result = good.output().await?;
    ensure!(result.status.success());
    let body: Value = serde_json::from_slice(&result.stdout)?;
    ensure!(body["transport_gap"] == true);
    for kind in ["--inventory", "--opportunities"] {
        let mut bad = run(vec!["--allow-insecure-http", kind]);
        let result = bad.output().await?;
        ensure!(
            !result.status.success()
                && !String::from_utf8_lossy(&result.stderr).contains(TOKEN)
                && result.stdout.is_empty()
        );
    }
    std::fs::write(&token, "synthetic-admin-incorrect-reader-credential")?;
    let mut bad = run(vec!["--allow-insecure-http"]);
    let result = bad.output().await?;
    ensure!(!result.status.success() && !String::from_utf8_lossy(&result.stderr).contains(TOKEN));
    Ok(())
}
