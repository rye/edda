//! Session samples from `pg_stat_activity`.
//!
//! The extension counts a statement only when it completes, so samples are the
//! only evidence of cancelled statements, open transactions and lock waits.
//! They also tie a statement to the component that ran it.
use super::scrub::truncate;
use crate::database::{Connection, performance::server};
use anyhow::Result;
use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Distinct statements, components and waits tracked in one window.
const QUERIES: usize = 2_000;
pub(crate) const COMPONENTS: usize = 16;
const GROUPS: usize = 100;
/// Sessions running different statements, each for this long, that must wait on
/// storage in one sample before the device rather than a query is suspected.
const STALLED_SESSIONS: usize = 3;
const STALLED_MS: f64 = 1_000.;
/// Original statement texts held in memory, never stored.
const TEXTS: usize = 256;

/// A session's process and when it sent the statement it is running.
pub(crate) type CallId = (i32, Option<DateTime<Utc>>);

/// A running call, remembered between samples and windows.
#[derive(Clone, Copy, Debug)]
struct Call {
	waiting: bool,
	/// How long the call had run when it was last seen to have been waiting.
	waited_until_ms: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct QueryActivity {
	pub(crate) components: BTreeMap<String, i64>,
	pub(crate) running_samples: i32,
	pub(crate) longest_running_ms: f64,
	/// Longest a call was seen executing since it last waited for a lock, not
	/// counting its commit. The extension may leave both out of a call's time.
	pub(crate) executing_ms: f64,
	/// The call that `executing_ms` describes was running in the latest sample.
	pub(crate) still_running: bool,
	pub(crate) longest: Option<CallId>,
	pub(crate) lock_wait_samples: i32,
}

/// Longest transaction seen for one component.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Transaction {
	pub(crate) longest_ms: f64,
	/// Longest time one of them sat idle while open.
	pub(crate) longest_idle_ms: f64,
	pub(crate) samples: i64,
	pub(crate) query_id: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LockWait {
	pub(crate) samples: i64,
	pub(crate) longest_ms: f64,
	pub(crate) query_id: Option<i64>,
	pub(crate) blocking_query_id: Option<i64>,
}

/// Samples in which unrelated sessions waited on storage at the same time.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Stalls {
	pub(crate) samples: i32,
	pub(crate) stalled: i32,
	/// Most stalled samples in a row.
	pub(crate) longest: i32,
	/// Current run of stalled samples.
	pub(crate) run: i32,
	pub(crate) components: BTreeSet<String>,
}

impl Stalls {
	fn record(&mut self, sessions: &[Session]) {
		self.samples = self.samples.saturating_add(1);
		let waiting = || {
			sessions
				.iter()
				.filter(|session| session.storage_wait && session.running_ms >= STALLED_MS)
		};
		let statements: HashSet<i64> = waiting().filter_map(|session| session.query_id).collect();
		if statements.len() < STALLED_SESSIONS {
			self.run = 0;
			return;
		}
		self.stalled = self.stalled.saturating_add(1);
		self.run = self.run.saturating_add(1);
		self.longest = self.longest.max(self.run);
		for session in waiting() {
			if self.components.len() < COMPONENTS {
				self.components.insert(session.component.clone());
			}
		}
	}
}

#[derive(Default)]
pub(crate) struct Activity {
	pub(crate) queries: HashMap<i64, QueryActivity>,
	pub(crate) transactions: BTreeMap<String, Transaction>,
	/// Keyed by the waiting and the blocking component.
	pub(crate) lock_waits: BTreeMap<(String, String), LockWait>,
	pub(crate) stalls: Stalls,
	/// Server time of the last sample.
	sampled_at: Option<DateTime<Utc>>,
	/// Calls running in the last sample.
	calls: HashMap<CallId, Call>,
}

/// A statement as its session sent it, literals included.
pub(crate) struct Original {
	pub(crate) text: String,
	pub(crate) truncated: bool,
	/// Sent by an Eddington process under the collector's own login, so it may be
	/// planned. Planning evaluates immutable functions, and SET ROLE would not
	/// contain one written by another login, because the function can undo it.
	pub(crate) own: bool,
	seen: u64,
}

impl Original {
	pub(crate) fn plannable(&self) -> bool {
		self.own && !self.truncated
	}
}

/// Bounded in-memory texts, oldest observation dropped first.
#[derive(Default)]
pub(crate) struct Originals {
	texts: HashMap<i64, Original>,
	clock: u64,
}

impl Originals {
	pub(crate) fn get(&self, query_id: i64) -> Option<&Original> {
		self.texts.get(&query_id)
	}

	fn known(&self) -> (Vec<i64>, Vec<i64>) {
		let known = self.texts.keys().copied().collect();
		let plannable = self
			.texts
			.iter()
			.filter(|(_, original)| original.plannable())
			.map(|(&id, _)| id)
			.collect();
		(known, plannable)
	}

	fn touch(&mut self, query_id: i64) {
		self.clock += 1;
		if let Some(original) = self.texts.get_mut(&query_id) {
			original.seen = self.clock;
		}
	}

	fn insert(&mut self, query_id: i64, mut original: Original) {
		self.clock += 1;
		original.seen = self.clock;
		self.texts.insert(query_id, original);
		if self.texts.len() > TEXTS
			&& let Some(oldest) = self
				.texts
				.iter()
				.min_by_key(|(_, original)| original.seen)
				.map(|(&id, _)| id)
		{
			self.texts.remove(&oldest);
		}
	}
}

#[derive(Clone, Debug, Default)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "each is an independent column of the sample"
)]
struct Session {
	pid: i32,
	component: String,
	query_id: Option<i64>,
	active: bool,
	/// Finished its last statement after the previous sample.
	recent: bool,
	query_start: Option<DateTime<Utc>>,
	running_ms: f64,
	transaction_ms: Option<f64>,
	idle_in_transaction_ms: Option<f64>,
	/// Waiting for a heavyweight lock.
	waiting: bool,
	/// Waiting for a file read, write or flush.
	storage_wait: bool,
	/// Committing, or waiting for a commit to reach storage.
	committing: bool,
	blocked_by: Vec<i32>,
}

pub(crate) fn component(application_name: Option<&str>) -> String {
	let name: String = application_name
		.unwrap_or_default()
		.chars()
		.filter(|ch| !ch.is_control())
		.collect();
	let mut name = name.trim().to_owned();
	truncate(&mut name, 64);
	if name.is_empty() {
		"(unnamed)".into()
	} else {
		name
	}
}

impl Activity {
	/// Reads one bounded sample. Text is fetched only for statements whose
	/// original is not held yet.
	pub(crate) async fn sample(
		&mut self,
		db: &mut Connection,
		originals: &mut Originals,
	) -> Result<()> {
		let (known, plannable) = originals.known();
		let rows = server::sessions(db, &known, &plannable, self.sampled_at).await?;
		let mut sessions = Vec::with_capacity(rows.len());
		for row in rows {
			self.sampled_at = Some(row.sampled_at);
			if let Some(id) = row.query_id {
				originals.touch(id);
				if let Some(text) = row.query {
					originals.insert(
						id,
						Original {
							text,
							truncated: row.truncated.unwrap_or_default(),
							own: row.own.unwrap_or_default(),
							seen: 0,
						},
					);
				}
			}
			sessions.push(Session {
				pid: row.pid,
				component: component(row.application_name.as_deref()),
				query_id: row.query_id,
				active: row.active,
				recent: row.recent,
				query_start: row.query_start,
				running_ms: row.running_ms,
				transaction_ms: row.transaction_ms,
				idle_in_transaction_ms: row.idle_in_transaction_ms,
				waiting: row.waiting,
				storage_wait: row.storage_wait,
				committing: row.committing,
				blocked_by: row.blocked_by,
			});
		}
		self.record(&sessions);
		Ok(())
	}

	fn record(&mut self, sessions: &[Session]) {
		self.stalls.record(sessions);
		for seen in self.queries.values_mut() {
			seen.still_running = false;
		}
		let earlier = std::mem::take(&mut self.calls);
		for session in sessions {
			let id = (session.pid, session.query_start);
			let waited_until_ms = match earlier.get(&id) {
				// The wait ended at an unknown time since the last sample.
				Some(call) if call.waiting => session.running_ms,
				Some(call) => call.waited_until_ms,
				None => 0.,
			};
			if session.active {
				self.calls.insert(
					id,
					Call {
						waiting: session.waiting,
						waited_until_ms,
					},
				);
			}
			if let Some(query_id) = session.query_id
				&& (session.active || session.recent)
				&& (self.queries.len() < QUERIES || self.queries.contains_key(&query_id))
			{
				let seen = self.queries.entry(query_id).or_default();
				if seen.components.len() < COMPONENTS
					|| seen.components.contains_key(&session.component)
				{
					*seen
						.components
						.entry(session.component.clone())
						.or_default() += 1;
				}
				if session.active {
					seen.running_samples = seen.running_samples.saturating_add(1);
					seen.longest_running_ms = seen.longest_running_ms.max(session.running_ms);
					let executing_ms = session.running_ms - waited_until_ms;
					if !session.committing && !session.waiting && executing_ms > seen.executing_ms {
						seen.executing_ms = executing_ms;
						seen.longest = Some(id);
					}
					seen.still_running |= seen.longest == Some(id);
				}
				if session.waiting {
					seen.lock_wait_samples = seen.lock_wait_samples.saturating_add(1);
				}
			}
			if let Some(open_ms) = session.transaction_ms
				&& (self.transactions.len() < GROUPS
					|| self.transactions.contains_key(&session.component))
			{
				let open = self
					.transactions
					.entry(session.component.clone())
					.or_default();
				open.samples += 1;
				if open_ms > open.longest_ms {
					open.longest_ms = open_ms;
					open.query_id = session.query_id;
				}
				open.longest_idle_ms = open
					.longest_idle_ms
					.max(session.idle_in_transaction_ms.unwrap_or_default());
			}
			if session.waiting {
				self.record_wait(session, sessions);
			}
		}
	}

	fn record_wait(&mut self, session: &Session, sessions: &[Session]) {
		// The first session in the queue that this sample can name. Background
		// workers and prepared transactions are not client sessions.
		let blocker = session
			.blocked_by
			.iter()
			.find_map(|pid| sessions.iter().find(|other| other.pid == *pid));
		let key = (
			session.component.clone(),
			blocker.map_or_else(
				|| "(not a client session)".to_owned(),
				|blocker| blocker.component.clone(),
			),
		);
		if self.lock_waits.len() >= GROUPS && !self.lock_waits.contains_key(&key) {
			return;
		}
		let wait = self.lock_waits.entry(key).or_default();
		wait.samples += 1;
		if wait.samples == 1 || session.running_ms > wait.longest_ms {
			wait.longest_ms = session.running_ms;
			wait.query_id = session.query_id;
			wait.blocking_query_id = blocker.and_then(|blocker| blocker.query_id);
		}
	}

	/// Starts the next window but keeps the sample clock, so an idle session is
	/// not attributed again, and the running calls.
	pub(crate) fn take(&mut self) -> Self {
		let sampled_at = self.sampled_at;
		let calls = self.calls.clone();
		std::mem::replace(
			self,
			Self {
				sampled_at,
				calls,
				..Self::default()
			},
		)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn session(pid: i32, component: &str) -> Session {
		Session {
			pid,
			component: component.into(),
			query_id: Some(i64::from(pid)),
			..Session::default()
		}
	}

	#[test]
	fn idle_sessions_attribute_a_statement_but_do_not_run_it() {
		let mut activity = Activity::default();
		activity.record(&[
			Session {
				recent: true,
				..session(1, "edd-a")
			},
			session(2, "edd-b"),
		]);
		assert_eq!(activity.queries.len(), 1);
		let seen = &activity.queries[&1];
		assert_eq!(seen.components["edd-a"], 1);
		assert_eq!(seen.running_samples, 0);
	}

	#[test]
	fn waits_name_the_blocking_component() {
		let mut activity = Activity::default();
		let waiting = Session {
			active: true,
			waiting: true,
			running_ms: 7000.,
			blocked_by: vec![99, 2],
			..session(1, "edd-a")
		};
		let blocking = Session {
			transaction_ms: Some(9000.),
			idle_in_transaction_ms: Some(8000.),
			..session(2, "edd-b")
		};
		activity.record(&[waiting.clone(), blocking]);
		let wait = &activity.lock_waits[&("edd-a".into(), "edd-b".into())];
		assert_eq!((wait.query_id, wait.blocking_query_id), (Some(1), Some(2)));
		assert!((wait.longest_ms - 7000.).abs() < 1e-9);
		let open = &activity.transactions["edd-b"];
		assert!((open.longest_idle_ms - 8000.).abs() < 1e-9);
		assert_eq!(activity.queries[&1].lock_wait_samples, 1);

		activity.record(&[waiting]);
		assert_eq!(
			activity.lock_waits[&("edd-a".into(), "(not a client session)".into())].samples,
			1
		);
	}

	#[test]
	fn a_stall_needs_three_unrelated_sessions_waiting_on_storage() {
		let waiting = |pid: i32| Session {
			active: true,
			storage_wait: true,
			running_ms: 1_000.,
			..session(pid, "edd-a")
		};
		let stalled = [waiting(1), waiting(2), waiting(3)];
		let mut activity = Activity::default();
		for sessions in [&stalled[..], &stalled, &stalled[..2], &stalled] {
			activity.record(sessions);
		}
		let stalls = &activity.stalls;
		assert_eq!((stalls.samples, stalls.stalled, stalls.longest), (4, 3, 2));
		assert!(stalls.components.contains("edd-a"));

		let mut activity = Activity::default();
		let same_statement = |pid| Session {
			query_id: Some(1),
			..waiting(pid)
		};
		activity.record(&[waiting(1), same_statement(2), same_statement(3)]);
		let brief = Session {
			running_ms: 999.,
			..waiting(3)
		};
		activity.record(&[waiting(1), waiting(2), brief]);
		let computing = Session {
			storage_wait: false,
			..waiting(3)
		};
		activity.record(&[waiting(1), waiting(2), computing]);
		assert_eq!((activity.stalls.samples, activity.stalls.stalled), (3, 0));
	}

	#[test]
	fn a_window_knows_whether_its_longest_call_ended() {
		let running = |pid, running_ms| Session {
			active: true,
			running_ms,
			query_id: Some(1),
			..session(pid, "edd-a")
		};
		let mut activity = Activity::default();
		activity.record(&[running(1, 4_000.)]);
		activity.record(&[running(1, 9_000.), running(2, 100.)]);
		let open = |activity: &Activity| activity.queries[&1].still_running;
		assert!(open(&activity));
		// Another call of the statement does not stand in for the long one.
		activity.record(&[running(2, 8_900.)]);
		assert!(!open(&activity));
		activity.record(&[]);
		assert!(!open(&activity));
	}

	#[test]
	fn execution_is_measured_from_the_end_of_a_lock_wait() {
		let sample = |running_ms, waiting| Session {
			active: true,
			running_ms,
			waiting,
			query_id: Some(1),
			query_start: DateTime::from_timestamp(1_700_000_000, 0),
			..session(1, "edd-a")
		};
		let executing = |activity: &Activity| activity.queries[&1].executing_ms;
		let mut activity = Activity::default();
		activity.record(&[sample(33_000., true)]);
		// The wait carries over into the next window.
		activity.take();
		activity.record(&[sample(38_000., false)]);
		assert!(executing(&activity).abs() < 1e-9);
		activity.record(&[sample(43_000., false)]);
		assert!((executing(&activity) - 5_000.).abs() < 1e-9);
		assert!(activity.queries[&1].still_running);
		// The session's next call did not wait.
		activity.record(&[Session {
			query_start: DateTime::from_timestamp(1_700_000_050, 0),
			..sample(6_000., false)
		}]);
		assert!((executing(&activity) - 6_000.).abs() < 1e-9);
	}

	#[test]
	fn commits_and_lock_waits_are_not_execution() {
		for (committing, waiting) in [(true, false), (false, true)] {
			let mut activity = Activity::default();
			let sample = |running_ms, committing, waiting| Session {
				active: true,
				running_ms,
				committing,
				waiting,
				query_id: Some(1),
				..session(1, "edd-a")
			};
			activity.record(&[sample(2_000., false, false)]);
			activity.record(&[sample(7_000., committing, waiting)]);
			let seen = &activity.queries[&1];
			assert!((seen.longest_running_ms - 7_000.).abs() < 1e-9);
			assert!((seen.executing_ms - 2_000.).abs() < 1e-9);
			// A long write often waits for the log. It has not ended.
			assert!(seen.still_running);
		}
	}

	#[test]
	fn tracked_groups_are_bounded() {
		let mut activity = Activity::default();
		for pid in 0..5000 {
			let name = format!("app-{pid}");
			activity.record(&[
				Session {
					active: true,
					waiting: true,
					transaction_ms: Some(1.),
					..session(pid, &name)
				},
				Session {
					active: true,
					query_id: Some(0),
					..session(pid, &name)
				},
			]);
		}
		assert_eq!(activity.queries.len(), QUERIES);
		assert_eq!(activity.queries[&0].components.len(), COMPONENTS);
		assert_eq!(activity.transactions.len(), GROUPS);
		assert_eq!(activity.lock_waits.len(), GROUPS);
	}

	#[test]
	fn component_names_are_bounded_text() {
		assert_eq!(component(None), "(unnamed)");
		assert_eq!(component(Some(" \u{7}\n")), "(unnamed)");
		assert_eq!(component(Some("edd-ui\n")), "edd-ui");
		assert!(component(Some(&"é".repeat(90))).len() <= 64);
	}

	#[test]
	fn held_texts_drop_the_oldest_observation() {
		let mut originals = Originals::default();
		let text = |own| Original {
			text: "SELECT 1".into(),
			truncated: false,
			own,
			seen: 0,
		};
		for id in 0..=i64::try_from(TEXTS).unwrap() {
			originals.insert(id, text(id % 2 == 0));
			originals.touch(0);
		}
		assert!(originals.get(0).is_some() && originals.get(1).is_none());
		let (known, plannable) = originals.known();
		assert_eq!(known.len(), TEXTS);
		assert!(plannable.iter().all(|id| id % 2 == 0));
	}
}
