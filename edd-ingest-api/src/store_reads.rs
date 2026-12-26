//! Bounded legacy reads. A slow Store mutex or snapshot never blocks Tokio;
//! timeout/cancellation does not release capacity while its worker still runs.
use crate::failure::{Failure, FailureKind, fail};
use crate::{App, Store};

use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

pub(super) fn slots() -> Arc<Semaphore> {
	Arc::new(Semaphore::new(4))
}
pub(super) async fn offload<T, F>(slots: &Arc<Semaphore>, work: F) -> Result<T, Failure>
where
	T: Send + 'static,
	F: FnOnce() -> Result<T, Failure> + Send + 'static,
{
	let permit = Arc::clone(slots)
		.try_acquire_owned()
		.map_err(|_busy| fail(FailureKind::Unavailable, "store_read_busy"))?;
	let worker = tokio::task::spawn_blocking(move || {
		let _permit = permit;
		work()
	});
	tokio::time::timeout(Duration::from_secs(2), worker)
		.await
		.map_err(|_elapsed| fail(FailureKind::Unavailable, "store_read_timeout"))?
		.map_err(|error| crate::failure::unavailable("store_read_worker_unavailable", error))?
}
pub(super) async fn store<T, F>(app: &App, unavailable: FailureKind, read: F) -> Result<T, Failure>
where
	T: Send + 'static,
	F: FnOnce(&Store) -> Result<T, Failure> + Send + 'static,
{
	let store = app.store.clone();
	offload(&app.read_slots, move || {
		let store = store
			.lock()
			.map_err(|()| fail(unavailable, "store_unavailable"))?;
		if store.failed {
			return Err(fail(FailureKind::Unavailable, "store_restart_required"));
		}
		read(&store)
	})
	.await
}

#[cfg(test)]
mod tests;
