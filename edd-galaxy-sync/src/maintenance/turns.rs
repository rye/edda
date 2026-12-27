//! One heavy job of the service at a time: a pass over the dumps and archives, or work on
//! the map's tiles.
//!
//! A pass goes first. It says that it is due, and a build then stops at its next
//! checkpoint, which takes seconds. The build goes on after the pass. The other way around
//! the whole pass runs, since an import has to end what it began.
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedMutexGuard, watch};

/// Nothing else that is heavy runs while this exists.
pub(super) type Turn = OwnedMutexGuard<()>;

#[derive(Clone)]
pub(super) struct Turns {
	heavy: Arc<Mutex<()>>,
	due: watch::Sender<bool>,
}

impl Turns {
	pub(super) fn new() -> Self {
		Self {
			heavy: Arc::default(),
			due: watch::Sender::new(false),
		}
	}

	/// For a pass. Waits until a build has stopped.
	pub(super) async fn take(&self) -> Turn {
		self.due.send_replace(true);
		let turn = Arc::clone(&self.heavy).lock_owned().await;
		self.due.send_replace(false);
		turn
	}

	/// [`Self::take`], or None if `shutdown` ends first.
	pub(super) async fn take_unless(
		&self,
		shutdown: impl Future<Output = std::io::Result<()>>,
	) -> std::io::Result<Option<Turn>> {
		tokio::select! {
			biased;
			signal = shutdown => signal.map(|()| None),
			turn = self.take() => Ok(Some(turn)),
		}
	}

	/// For the tiles, if no pass runs or is due.
	pub(super) fn try_take(&self) -> Option<Turn> {
		if *self.due.borrow() {
			return None;
		}
		Arc::clone(&self.heavy).try_lock_owned().ok()
	}

	/// Completes when a pass waits for its turn.
	pub(super) async fn pass_is_due(&self) {
		// The sender is in `self`, so this ends only with a pass.
		let _ = self.due.subscribe().wait_for(|due| *due).await;
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::time::Duration;

	#[tokio::test(start_paused = true)]
	async fn a_pass_goes_before_a_build_and_never_beside_one() {
		let turns = Turns::new();
		let building = turns.try_take().expect("nothing runs");
		assert!(turns.try_take().is_none());
		let waiting = turns.pass_is_due();
		tokio::pin!(waiting);
		assert!(futures_util::poll!(&mut waiting).is_pending());

		let pass = turns.take();
		tokio::pin!(pass);
		assert!(futures_util::poll!(&mut pass).is_pending());
		waiting.await;
		drop(building);
		// The build may not take the turn again before the pass that asked for it.
		assert!(turns.try_take().is_none());
		let pass = pass.await;
		assert!(turns.try_take().is_none());
		drop(pass);
		assert!(turns.try_take().is_some());
		let due = tokio::time::timeout(Duration::from_secs(1), turns.pass_is_due());
		assert!(due.await.is_err());
	}
}
