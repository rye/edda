//! Open event streams, which have to end with the session that opened them.
use crate::database::Database;
use std::{
	collections::HashMap,
	sync::{Mutex, PoisonError},
	time::Duration,
};
use tokio::sync::watch;
use uuid::Uuid;

/// Another process, such as `eddington accounts`, can end a session too.
const CHECK: Duration = Duration::from_secs(10);
/// Checks in a row that may fail before the streams end anyway.
const PATIENCE: u32 = 6;

/// Tells when a session has ended, for an answer that outlives its request.
///
/// It notices at once if the session ends through this [`Accounts`](crate::Accounts), for
/// example when the user signs out. A session can also end because of its age, or in
/// another process such as `eddington accounts`.
/// [`Accounts::watch`](crate::Accounts::watch) notices that, and has to be running for
/// it.
#[derive(Clone, Debug)]
pub struct Guard(watch::Receiver<bool>);

impl Guard {
	/// Whether the session goes on, as far as this process knows.
	#[must_use]
	pub fn is_valid(&self) -> bool {
		!*self.0.borrow() && self.0.has_changed().is_ok()
	}

	/// Whether both guards are of one session.
	///
	/// This can be relied on only while you keep one of the guards. Without any guard,
	/// the session gets a new one that is not the same as the old.
	#[must_use]
	pub fn is_same(&self, other: &Self) -> bool {
		self.0.same_channel(&other.0)
	}

	/// Waits until the session has ended. It can be cancelled at any time.
	pub async fn ended(&self) {
		let _ = self.0.clone().wait_for(|ended| *ended).await;
	}
}

#[derive(Default)]
pub(crate) struct Live(Mutex<HashMap<Uuid, watch::Sender<bool>>>);

impl Live {
	pub(crate) fn guard(&self, session: Uuid) -> Guard {
		let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		// Requests that are over no longer need theirs.
		open.retain(|_, sender| sender.receiver_count() > 0);
		Guard(
			open.entry(session)
				.or_insert_with(|| watch::channel(false).0)
				.subscribe(),
		)
	}

	pub(crate) fn end(&self, sessions: impl IntoIterator<Item = Uuid>) {
		let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		for session in sessions {
			if let Some(sender) = open.remove(&session) {
				sender.send_replace(true);
			}
		}
	}

	fn sessions(&self) -> Vec<Uuid> {
		let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		open.retain(|_, sender| sender.receiver_count() > 0);
		open.keys().copied().collect()
	}

	/// Ends the streams of sessions that the database no longer has.
	pub(crate) async fn watch(
		&self,
		database: &Database,
		domains: &[String],
		mut shutdown: watch::Receiver<bool>,
	) {
		let mut failures = 0;
		loop {
			tokio::select! {
				_ = shutdown.wait_for(|stopping| *stopping) => return,
				() = tokio::time::sleep(CHECK) => {}
			}
			let sessions = self.sessions();
			if sessions.is_empty() {
				failures = 0;
				continue;
			}
			if let Ok(ended) = database.ended_sessions(&sessions, domains).await {
				failures = 0;
				self.end(ended);
			} else {
				failures += 1;
				if failures >= PATIENCE {
					self.end(sessions);
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn ending_a_session_reaches_every_stream_it_opened() {
		let live = Live::default();
		let (one, two) = (Uuid::new_v4(), Uuid::new_v4());
		let (first, second, other) = (live.guard(one), live.guard(one), live.guard(two));
		assert!(first.is_valid() && second.is_valid());
		assert!(first.is_same(&second) && !first.is_same(&other));
		live.end([one]);
		first.ended().await;
		second.ended().await;
		assert!(!first.is_valid() && !second.is_valid() && other.is_valid());
		drop(other);
		assert_eq!(live.sessions(), Vec::<Uuid>::new());
	}
}
