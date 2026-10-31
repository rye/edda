//! Bounded journal ingress. Credentials are checked before buffering JSON.
use super::{App, Credential, ingest};
use anyhow::Result;
use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::post,
};
use edda_journal_protocol::MAX_BATCH_BYTES;
use std::{sync::Arc, time::Duration};
use tokio::sync::{Semaphore, watch};

pub(crate) use crate::work::UploadPermit;
#[derive(Clone)]
struct UploadBoundary {
    credential: Credential,
    slots: Arc<Semaphore>,
}
pub(super) fn upload_router(app: &App) -> Router<App> {
    protect(
        Router::new().route("/v1/collector/events", post(ingest)),
        app.credentials.collector,
    )
}
pub(crate) fn protect<S: Clone + Send + Sync + 'static>(
    router: Router<S>,
    credential: Credential,
) -> Router<S> {
    router.route_layer(middleware::from_fn_with_state(
        UploadBoundary {
            credential,
            slots: Arc::new(Semaphore::new(2)),
        },
        upload,
    ))
}
fn reject(status: StatusCode) -> Response {
    let mut response = status.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}
async fn upload(State(boundary): State<UploadBoundary>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    if headers.len() > 64
        || headers
            .iter()
            .map(|(name, value)| name.as_str().len() + value.len())
            .sum::<usize>()
            > 16384
    {
        return reject(StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE);
    }
    if headers.get_all(header::AUTHORIZATION).iter().count() != 1
        || !boundary.credential.authorizes(headers)
    {
        return reject(StatusCode::UNAUTHORIZED);
    }
    let Ok(permit) = boundary.slots.clone().try_acquire_owned() else {
        return reject(StatusCode::TOO_MANY_REQUESTS);
    };
    let (parts, body) = request.into_parts();
    let bytes = match tokio::time::timeout(
        Duration::from_secs(5),
        axum::body::to_bytes(body, MAX_BATCH_BYTES),
    )
    .await
    {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => return reject(StatusCode::PAYLOAD_TOO_LARGE),
        Err(_) => return reject(StatusCode::REQUEST_TIMEOUT),
    };
    let mut request = Request::from_parts(parts, Body::from(bytes));
    // The handler moves a clone into its persistence worker. Dropping a caller
    // or its HTTP future cannot release capacity while that worker still owns
    // the request and performs a potentially committed filesystem operation.
    let permit = Arc::new(UploadPermit { _permit: permit });
    request.extensions_mut().insert(permit.clone());
    let mut response = next.run(request).await;
    drop(permit);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

/// Finite physical connections include uploads, health, reads and live SSE.
/// Streams retain their connection until disconnect/shutdown; no arbitrary
/// lifetime cutoff is imposed on the supported live event subscription.
pub(super) async fn serve(
    listener: tokio::net::TcpListener,
    app: Router,
    shutdown: watch::Receiver<bool>,
    tls: Option<edda_http::TlsConfig>,
) -> Result<()> {
    edda_http::serve_transport(
        listener,
        app,
        edda_http::Limits {
            connections: 32,
            header_timeout: Duration::from_secs(3),
            header_buffer_bytes: 32768,
            max_headers: Some(64),
            keep_alive: false,
            connection_lifetime: None,
            overload_backoff: Duration::from_millis(25),
            shutdown: edda_http::Shutdown::Graceful(Duration::from_secs(5)),
        },
        shutdown,
        tls,
    )
    .await
}

#[cfg(test)]
mod review_tests;
