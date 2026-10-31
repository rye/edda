//! Separate private latest-file authority. Companion data never enters journal reduction.
use crate::{Credentials, http_boundary};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use edda_journal_protocol::{CompanionSnapshot, MAX_BATCH_BYTES, valid_companion_name};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
struct Files {
    root: Arc<PathBuf>,
    lock: Arc<Mutex<()>>,
    credentials: Credentials,
    collector: Arc<String>,
    reads: Arc<tokio::sync::Semaphore>,
    history: Arc<Mutex<crate::market_history::History>>,
}

pub(crate) fn router(
    root: PathBuf,
    credentials: Credentials,
    collector: String,
) -> anyhow::Result<Router> {
    fs::create_dir_all(&root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        if let Some(parent) = root.parent() {
            std::fs::File::open(parent)?.sync_all()?;
        }
    }
    let mut history = crate::market_history::History::open(root.join("market-history"))?;
    if root.join("Market.json").exists() {
        history.capture(&load(&root.join("Market.json"))?)?;
    }
    let files = Files {
        root: Arc::new(root),
        lock: Arc::new(Mutex::new(())),
        credentials: credentials.clone(),
        collector: Arc::new(collector),
        reads: Arc::new(tokio::sync::Semaphore::new(4)),
        history: Arc::new(Mutex::new(history)),
    };
    Ok(http_boundary::protect(
        Router::new().route("/v1/collector/files", post(upload)),
        credentials.collector,
    )
    .route("/v1/commander/files/{name}", get(read))
    .route("/v1/commander/market-snapshots", get(list_markets))
    .route("/v1/commander/market-snapshots/{id}", get(read_market))
    .layer(DefaultBodyLimit::max(MAX_BATCH_BYTES))
    .with_state(files))
}

type Error = (StatusCode, &'static str);
fn internal(_: impl std::fmt::Debug) -> Error {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "companion storage unavailable",
    )
}

async fn upload(
    State(files): State<Files>,
    Extension(permit): Extension<Arc<http_boundary::UploadPermit>>,
    Json(snapshot): Json<CompanionSnapshot>,
) -> Result<Json<Value>, Error> {
    if snapshot.collector_id != *files.collector {
        return Err((StatusCode::FORBIDDEN, "collector not enrolled"));
    }
    if !snapshot.valid() {
        return Err((StatusCode::BAD_REQUEST, "invalid companion snapshot"));
    }
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let _lock = files.lock.lock().map_err(internal)?;
        let path = files.root.join(&snapshot.name);
        if !path.exists() && fs::read_dir(&*files.root).map_err(internal)?.count() >= 64 { return Err((StatusCode::INSUFFICIENT_STORAGE, "companion file capacity reached")); }
        if path.exists() {
            let old = load(&path).map_err(internal)?;
            if old["snapshot"]["sha256"].as_str() == Some(&snapshot.sha256) { return Ok(Json(json!({"name":snapshot.name,"sha256":snapshot.sha256}))); }
        }
        let value = json!({"snapshot":snapshot,"received_at_unix":crate::now(),"retention":"latest_observed_version"});
        files.history.lock().map_err(internal)?.capture(&value).map_err(internal)?;
        let bytes = serde_json::to_vec(&value).map_err(internal)?;
        let temp = files.root.join(".incoming");
        // Only one writer owns this directory under the server authority lock.
        let mut options = OpenOptions::new(); options.write(true).create(true).truncate(true);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600).custom_flags(libc::O_NOFOLLOW); }
        let mut file = options.open(&temp).map_err(internal)?;
        file.write_all(&bytes).map_err(internal)?; file.sync_all().map_err(internal)?;
        fs::rename(&temp, &path).map_err(internal)?;
        #[cfg(unix)] { std::fs::File::open(&*files.root).map_err(internal)?.sync_all().map_err(internal)?; }
        Ok(Json(json!({"name":snapshot.name,"sha256":snapshot.sha256})))
    }).await.map_err(internal)?
}

async fn market_read(
    files: Files,
    headers: HeaderMap,
    operation: impl FnOnce(&crate::market_history::History) -> Result<Value, Error> + Send + 'static,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<Value>,
    ),
    Error,
> {
    if !files.credentials.reader.authorizes(&headers) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    let permit = files
        .reads
        .clone()
        .try_acquire_owned()
        .map_err(|_| (StatusCode::TOO_MANY_REQUESTS, "market reads busy"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let history = files.history.lock().map_err(internal)?;
        Ok((
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(operation(&history)?),
        ))
    })
    .await
    .map_err(internal)?
}

async fn list_markets(
    State(files): State<Files>,
    headers: HeaderMap,
    Query(query): Query<crate::market_history::Query>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<Value>,
    ),
    Error,
> {
    market_read(files, headers, move |history| {
        history
            .list(&query)
            .map_err(|_| (StatusCode::BAD_REQUEST, "invalid market query"))
    })
    .await
}

async fn read_market(
    State(files): State<Files>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<Value>,
    ),
    Error,
> {
    if !crate::market_history::valid_id(&id) {
        return Err((StatusCode::BAD_REQUEST, "invalid snapshot id"));
    }
    market_read(files, headers, move |history| {
        history
            .read(&id)
            .map_err(internal)?
            .ok_or((StatusCode::NOT_FOUND, "market snapshot not found"))
    })
    .await
}

fn load(path: &std::path::Path) -> anyhow::Result<Value> {
    use anyhow::ensure;
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_BATCH_BYTES as u64,
        "invalid stored companion"
    );
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_BATCH_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_BATCH_BYTES, "oversize stored companion");
    Ok(serde_json::from_slice(&bytes)?)
}

async fn read(
    State(files): State<Files>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<Value>,
    ),
    Error,
> {
    if !files.credentials.reader.authorizes(&headers) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    if !valid_companion_name(&name) {
        return Err((StatusCode::BAD_REQUEST, "invalid companion name"));
    }
    let permit = files
        .reads
        .clone()
        .try_acquire_owned()
        .map_err(|_| (StatusCode::TOO_MANY_REQUESTS, "companion reads busy"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let _lock = files.lock.lock().map_err(internal)?;
        let path = files.root.join(name);
        if !path.exists() {
            return Err((StatusCode::NOT_FOUND, "no observed companion snapshot"));
        }
        Ok((
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(load(&path).map_err(internal)?),
        ))
    })
    .await
    .map_err(internal)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use sha2::{Digest, Sha256};
    use tower::ServiceExt;

    #[tokio::test]
    async fn file_audiences_integrity_latest_replacement_and_restart() {
        let root = std::env::temp_dir().join(format!("edda-file-api-{}", uuid::Uuid::new_v4()));
        let credentials = Credentials::new(
            "synthetic-collector-audience-token",
            "synthetic-reader-audience-token",
            None,
            false,
        )
        .unwrap();
        let app = router(root.clone(), credentials.clone(), "gaspra".into()).unwrap();
        let mut snapshot = CompanionSnapshot {
            schema_version: 1,
            collector_id: "gaspra".into(),
            name: "Market.json".into(),
            captured_at_unix: 10,
            content: "{\"MarketID\":18446744073709551615,\"Items\":[]}".into(),
            sha256: String::new(),
        };
        snapshot.sha256 = format!("{:x}", Sha256::digest(snapshot.content.as_bytes()));
        let upload = |s: &CompanionSnapshot, token: &str| {
            Request::post("/v1/collector/files")
                .header("Authorization", format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .body(Body::from(serde_json::to_vec(s).unwrap()))
                .unwrap()
        };
        let read = |token: &str| {
            Request::get("/v1/commander/files/Market.json")
                .header("Authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap()
        };
        assert_eq!(
            app.clone()
                .oneshot(upload(&snapshot, "synthetic-reader-audience-token"))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            app.clone()
                .oneshot(read("synthetic-reader-audience-token"))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        for _ in 0..2 {
            assert_eq!(
                app.clone()
                    .oneshot(upload(&snapshot, "synthetic-collector-audience-token"))
                    .await
                    .unwrap()
                    .status(),
                StatusCode::OK
            );
        }
        let original = fs::read(root.join("Market.json")).unwrap();
        assert_eq!(
            app.clone()
                .oneshot(read("synthetic-collector-audience-token"))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        snapshot.content = "{\"Items\":[{\"Name\":\"platinum\",\"SellPrice\":123}]}".into();
        assert_eq!(
            app.clone()
                .oneshot(upload(&snapshot, "synthetic-collector-audience-token"))
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(fs::read(root.join("Market.json")).unwrap(), original);
        snapshot.sha256 = format!("{:x}", Sha256::digest(snapshot.content.as_bytes()));
        assert_eq!(
            app.oneshot(upload(&snapshot, "synthetic-collector-audience-token"))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let restarted = router(root.clone(), credentials, "gaspra".into()).unwrap();
        let response = restarted
            .oneshot(read("synthetic-reader-audience-token"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let view: Value = serde_json::from_slice(
            &to_bytes(response.into_body(), MAX_BATCH_BYTES)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(view["snapshot"]["content"], snapshot.content);
        fs::remove_dir_all(root).unwrap();
    }
}
