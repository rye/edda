//! Independent cancellation proof. The negative control deliberately omits the
//! worker's Arc while retaining the same middleware/request lifecycle.
use super::*;
use crate::{Credentials, Store};
use anyhow::{Context, ensure};
use axum::{
    Extension, Json,
    http::{HeaderMap, Request as HttpRequest},
};
use edda_domain::CommanderId;
use edda_events::Hub;
use edda_journal_protocol::{JournalBatch, JournalRecord, event_id};
use std::{
    fs,
    path::PathBuf,
    sync::{Mutex, Weak},
};
use tower::ServiceExt;

const COLLECTOR: &str = "synthetic-retained-upload-collector-0001";
const READER: &str = "synthetic-retained-upload-reader-0002";
struct Owned(PathBuf);
impl Owned {
    fn new() -> Result<Self> {
        let path =
            std::env::temp_dir().join(format!("edda-upload-review-{}", uuid::Uuid::new_v4()));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[derive(Clone)]
struct Observed {
    app: App,
    weak: Arc<Mutex<Vec<Weak<UploadPermit>>>>,
    actual_handler: bool,
}
async fn monitored(
    State(observed): State<Observed>,
    headers: HeaderMap,
    Extension(permit): Extension<Arc<UploadPermit>>,
    Json(batch): Json<JournalBatch>,
) -> Response {
    observed.weak.lock().unwrap().push(Arc::downgrade(&permit));
    if observed.actual_handler {
        // Poll the real handler through its spawn_blocking await. No async yield
        // occurs between recording Weak and transferring ownership to its worker.
        ingest(State(observed.app), headers, Extension(permit), Json(batch))
            .await
            .into_response()
    } else {
        // Unsafe negative control: after request cancellation the detached worker
        // still exists, but only middleware had retained its capacity permit.
        drop(permit);
        let app = observed.app;
        tokio::task::spawn_blocking(move || {
            let _locked = app.store.lock().unwrap();
        })
        .await
        .unwrap();
        StatusCode::NO_CONTENT.into_response()
    }
}
fn request(sequence: u64) -> HttpRequest<Body> {
    let raw = "{\"event\":\"Fileheader\"}\n".to_owned();
    let offset = sequence * 100;
    let batch = JournalBatch {
        schema_version: 1,
        collector_id: "synthetic".into(),
        stream_id: "synthetic-review-stream".into(),
        batch_id: uuid::Uuid::new_v4().to_string(),
        records: vec![JournalRecord {
            sequence,
            event_id: event_id("synthetic-file", offset, &raw),
            file_id: "synthetic-file".into(),
            byte_offset: offset,
            raw_line: raw,
        }],
    };
    HttpRequest::post("/v1/collector/events")
        .header(header::AUTHORIZATION, format!("Bearer {COLLECTOR}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&batch).unwrap()))
        .unwrap()
}
async fn case(actual_handler: bool) -> Result<()> {
    let owned = Owned::new()?;
    let store = Arc::new(Mutex::new(Store::open(
        owned.0.join("store"),
        "synthetic".into(),
    )?));
    let (_sender, shutdown) = watch::channel(false);
    let app = App {
        store: store.clone().into(),
        read_slots: crate::store_reads::slots(),
        freshness: None,
        credentials: Credentials::new(COLLECTOR, READER, None, false)?,
        commander_id: CommanderId::new("synthetic")?,
        collector_id: Arc::new("synthetic".into()),
        hub: Hub::new(0),
        shutdown,
    };
    let slots = Arc::new(Semaphore::new(2));
    let weak = Arc::new(Mutex::new(Vec::<Weak<UploadPermit>>::new()));
    let boundary = UploadBoundary {
        credential: app.credentials.collector,
        slots: slots.clone(),
    };
    let app = Router::new()
        .route("/v1/collector/events", post(monitored))
        .route_layer(middleware::from_fn_with_state(boundary, upload))
        .with_state(Observed {
            app,
            weak: weak.clone(),
            actual_handler,
        });
    let (held_sender, held) = tokio::sync::oneshot::channel();
    let (release_sender, release) = std::sync::mpsc::channel();
    let blocked = store.clone();
    let blocker = tokio::task::spawn_blocking(move || {
        let _lock = blocked.lock().unwrap();
        let _ = held_sender.send(());
        // A failed test cannot strand a blocking-pool thread indefinitely.
        let _ = release.recv_timeout(Duration::from_secs(10));
    });
    held.await?;
    let first = tokio::spawn(app.clone().oneshot(request(1)));
    let second = tokio::spawn(app.clone().oneshot(request(2)));
    let result = async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while weak.lock().unwrap().len() != 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .context("real ingest handlers did not enqueue bounded workers")?;
        ensure!(slots.available_permits() == 0);
        first.abort();
        second.abort();
        let _ = first.await;
        let _ = second.await;
        // Both request futures are gone. Weak never keeps the permit alive. A
        // remaining strong count can only belong to the uncancellable worker.
        let counts: Vec<usize> = weak
            .lock()
            .unwrap()
            .iter()
            .map(Weak::strong_count)
            .collect();
        if actual_handler {
            ensure!(
                counts == [1, 1] && slots.available_permits() == 0,
                "cancelled request released capacity before its persistence worker finished"
            );
        } else {
            ensure!(
                counts == [0, 0] && slots.available_permits() == 2,
                "negative control failed to expose the missing worker transfer"
            );
        }
        let mut probe = request(3);
        *probe.body_mut() = Body::from("{}");
        let response =
            tokio::time::timeout(Duration::from_secs(1), app.clone().oneshot(probe)).await??;
        ensure!(
            response.status()
                == if actual_handler {
                    StatusCode::TOO_MANY_REQUESTS
                } else {
                    StatusCode::UNPROCESSABLE_ENTITY
                },
            "probe did not distinguish worker-owned and request-owned permits"
        );
        Ok::<_, anyhow::Error>(())
    }
    .await;
    // Always release workers and wait for their permit drop before removing the
    // self-owned raw directory, even when an assertion above failed.
    let _ = release_sender.send(());
    blocker.await?;
    tokio::time::timeout(Duration::from_secs(2), async {
        while slots.available_permits() != 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    result?;
    if actual_handler {
        ensure!(
            store.lock().unwrap().received_through == 2,
            "disconnected callers' existing persistence work did not finish"
        );
        let response = app.oneshot(request(3)).await?;
        ensure!(response.status() == StatusCode::OK);
        ensure!(
            store.lock().unwrap().received_through == 3,
            "released capacity could not accept a subsequent batch"
        );
    }
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_http_request_keeps_capacity_until_real_blocking_ingest_finishes() -> Result<()> {
    case(false).await?;
    case(true).await
}
