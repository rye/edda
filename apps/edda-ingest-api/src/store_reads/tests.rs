use super::*;
use crate::{Credentials, router};
use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use axum::{body::Body, http::Request};
use edda_domain::CommanderId;
use edda_events::Hub;
use serde_json::Value;
use std::{fs, path::PathBuf, sync::Mutex};
use tower::ServiceExt;
const READER: &str = "synthetic-read-offload-private-token";
const INTEREST: &str = "synthetic-read-offload-interest-token";
struct Owned(PathBuf);
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn request(path: &str, token: Option<&str>) -> Request<Body> {
    let mut request = Request::get(path);
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    request.body(Body::empty()).unwrap()
}
async fn failure(response: axum::response::Response, code: &str) -> Result<()> {
    ensure!(response.status() == StatusCode::SERVICE_UNAVAILABLE);
    let value: Value =
        serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 4096).await?)?;
    ensure!(value["error"] == code);
    Ok(())
}
// A single Tokio thread makes synchronous-lock regressions observable: health
// and timeout polling must progress while all four read workers wait on Store.
#[tokio::test(flavor = "current_thread")]
async fn slow_store_reads_keep_tokio_live_and_capacity_owned_after_abort_and_timeout() -> Result<()>
{
    let root = std::env::temp_dir().join(format!("edda-read-offload-{}", uuid::Uuid::new_v4()));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&root)?;
    let owned = Owned(root);
    let store = Arc::new(Mutex::new(Store::open(
        owned.0.join("store"),
        "synthetic".into(),
    )?));
    let (_sender, shutdown) = tokio::sync::watch::channel(false);
    let app = App {
        store: store.clone().into(),
        read_slots: slots(),
        freshness: None,
        credentials: Credentials::new(
            "synthetic-read-offload-collector-token",
            READER,
            Some(INTEREST),
            false,
        )?,
        commander_id: CommanderId::new("synthetic")?,
        collector_id: Arc::new("synthetic".into()),
        hub: Hub::new(0),
        shutdown,
    };
    let capacity = app.read_slots.clone();
    let routes = router(app);
    let (held_sender, held) = tokio::sync::oneshot::channel();
    let (release_sender, release) = std::sync::mpsc::channel();
    let blocked = store.clone();
    let blocker = tokio::task::spawn_blocking(move || {
        let _lock = blocked.lock().unwrap();
        let _ = held_sender.send(());
        let _ = release.recv_timeout(Duration::from_secs(10));
    });
    held.await?;
    let mut calls = Vec::new();
    for _ in 0..4 {
        calls.push(tokio::spawn(
            routes
                .clone()
                .oneshot(request("/v1/commander/context", Some(READER))),
        ));
    }
    let result = async {
        tokio::time::timeout(Duration::from_secs(1), async {
            while capacity.available_permits() != 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .context("read workers blocked the Tokio scheduler")?;
        let started = std::time::Instant::now();
        ensure!(
            tokio::time::timeout(
                Duration::from_millis(250),
                routes.clone().oneshot(request("/health/live", None))
            )
            .await??
            .status()
                == StatusCode::OK,
            "liveness blocked behind Store"
        );
        ensure!(started.elapsed() < Duration::from_millis(250));
        failure(
            routes
                .clone()
                .oneshot(request("/health/ready", None))
                .await?,
            "store_read_busy",
        )
        .await?;
        for path in [
            "/v1/commander/context",
            "/v1/commander/inventory",
            "/v1/commander/body-context",
            "/v1/commander/opportunities",
            "/v1/commander/events",
        ] {
            failure(
                routes.clone().oneshot(request(path, Some(READER))).await?,
                "store_read_busy",
            )
            .await?;
        }
        failure(
            routes
                .clone()
                .oneshot(request("/internal/v1/commander-interest", Some(INTEREST)))
                .await?,
            "store_read_busy",
        )
        .await?;
        ensure!(
            routes
                .clone()
                .oneshot(request("/v1/commander/context", Some(INTEREST)))
                .await?
                .status()
                == StatusCode::UNAUTHORIZED,
            "busy store bypassed reader audience"
        );
        for call in calls.iter().take(2) {
            call.abort();
        }
        for call in calls.iter_mut().take(2) {
            let _ = call.await;
        }
        ensure!(
            capacity.available_permits() == 0,
            "aborted caller released its still-blocked read worker capacity"
        );
        for call in calls.iter_mut().skip(2) {
            failure(call.await??, "store_read_timeout").await?;
        }
        ensure!(
            capacity.available_permits() == 0,
            "timed-out caller released its still-blocked read worker capacity"
        );
        failure(
            routes
                .clone()
                .oneshot(request("/health/ready", None))
                .await?,
            "store_read_busy",
        )
        .await?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    let _ = release_sender.send(());
    blocker.await?;
    tokio::time::timeout(Duration::from_secs(2), async {
        while capacity.available_permits() != 4 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    result?;
    ensure!(
        store.lock().unwrap().received_through == 0,
        "read worker mutated receipt progress"
    );
    ensure!(
        routes
            .clone()
            .oneshot(request("/health/ready", None))
            .await?
            .status()
            == StatusCode::OK
    );
    let stream = routes
        .oneshot(request("/v1/commander/events", Some(READER)))
        .await?;
    ensure!(
        stream.status() == StatusCode::OK && capacity.available_permits() == 4,
        "live SSE retained an initial-read permit for its body lifetime"
    );
    drop(stream);
    Ok(())
}
