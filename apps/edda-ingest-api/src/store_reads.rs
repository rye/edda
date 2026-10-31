//! Bounded legacy reads. A slow Store mutex or snapshot never blocks Tokio;
//! timeout/cancellation does not release capacity while its worker still runs.
use crate::failure::{Failure, FailureKind, fail};
use crate::{App, Store};

use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

pub(super) fn slots() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(4))
}
pub(super) async fn offload<T, F>(app: &App, work: F) -> Result<T, Failure>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, Failure> + Send + 'static,
{
    let permit = app
        .read_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| fail(FailureKind::Unavailable, "store_read_busy"))?;
    let worker = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    });
    tokio::time::timeout(Duration::from_secs(2), worker)
        .await
        .map_err(|_| fail(FailureKind::Unavailable, "store_read_timeout"))?
        .map_err(|_| fail(FailureKind::Unavailable, "store_read_worker_unavailable"))?
}
pub(super) async fn store<T, F>(app: &App, unavailable: FailureKind, read: F) -> Result<T, Failure>
where
    T: Send + 'static,
    F: FnOnce(&Store) -> Result<T, Failure> + Send + 'static,
{
    let store = app.store.clone();
    offload(app, move || {
        let store = store
            .lock()
            .map_err(|_| fail(unavailable, "store_unavailable"))?;
        if store.failed {
            return Err(fail(FailureKind::Unavailable, "store_restart_required"));
        }
        read(&store)
    })
    .await
}

#[cfg(test)]
mod tests;
