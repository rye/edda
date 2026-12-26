//! Manual requests for a daily or weekly dump, taken between scheduled passes.
//!
//! They are optional. Nothing that goes wrong with them may end the schedule or replace
//! what the last scheduled pass reported. Only a lost lease ends maintenance.
use super::{
	Ended, RETRY,
	database::{self, Connection, Fence, Fenced, Lost, maintenance as stored},
};
use crate::{interrupt::is_clean_import_stop, spansh_chain};
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

/// How long to wait before looking again for a table that is absent or not granted.
const RECHECK: Duration = Duration::from_secs(60);

fn lease_lost(error: &anyhow::Error) -> bool {
	error.is::<Fenced>() || error.is::<Lost>()
}

/// The request table, as the holder of the lease uses it.
pub(super) trait Table {
	/// Whether the table is there and this login may use it.
	async fn available(&mut self) -> Result<bool>;
	/// Ends the requests that a former holder left running.
	async fn interrupt(&mut self) -> Result<()>;
	async fn take(&mut self) -> Result<Option<String>>;
	async fn finish(&mut self, tier: &str, outcome: &str) -> Result<()>;
	/// Forget a connection that an abandoned statement may still use.
	fn disconnect(&mut self);
}

/// Has a connection of its own, so that a slow request cannot damage the one that
/// writes the schedule's status.
pub(super) struct Stored<'a> {
	url: Option<&'a str>,
	fence: &'a Fence,
	connection: Option<Connection>,
}

impl<'a> Stored<'a> {
	pub(super) fn new(url: Option<&'a str>, fence: &'a Fence) -> Self {
		Self {
			url,
			fence,
			connection: None,
		}
	}

	async fn db(&mut self) -> Result<&mut Connection> {
		Ok(match &mut self.connection {
			Some(db) => db,
			empty => empty.insert(stored::connect_for_requests(self.url).await?),
		})
	}
}

impl Table for Stored<'_> {
	async fn available(&mut self) -> Result<bool> {
		stored::accepts_requests(self.db().await?).await
	}

	async fn interrupt(&mut self) -> Result<()> {
		let fence = self.fence;
		stored::interrupt_requests(self.db().await?, fence).await
	}

	async fn take(&mut self) -> Result<Option<String>> {
		let fence = self.fence;
		stored::take_request(self.db().await?, fence).await
	}

	async fn finish(&mut self, tier: &str, outcome: &str) -> Result<()> {
		let fence = self.fence;
		stored::finish_request(self.db().await?, fence, tier, outcome).await
	}

	fn disconnect(&mut self) {
		self.connection = None;
	}
}

#[derive(Clone, Copy)]
enum Access {
	/// The database has not answered, or the last use of the table failed.
	Unknown,
	Granted,
	Missing {
		since: Instant,
	},
}

pub(super) struct Requests<T> {
	table: T,
	access: Access,
	/// An outcome that is not in the table yet. It goes there before another request is
	/// taken, which would mark this one as interrupted.
	unrecorded: Option<(String, &'static str)>,
	failing: bool,
}

impl<T: Table> Requests<T> {
	pub(super) fn new(table: T) -> Self {
		Self {
			table,
			access: Access::Unknown,
			unrecorded: None,
			failing: false,
		}
	}

	/// Ends what a former holder left running. Without this, such a request looks alive
	/// again as soon as the status row names the new lease. The first poll makes up for a
	/// failure.
	pub(super) async fn start(&mut self) -> Result<()> {
		let started = tokio::time::timeout(RETRY, async {
			if self.available().await? {
				self.table.interrupt().await?;
			}
			Ok(())
		})
		.await;
		self.settle(started).map(|_| ())
	}

	/// Waits for a request, or until the next scheduled pass is due. A claim is not
	/// canceled at that time.
	pub(super) async fn wait(&mut self, scheduled: DateTime<Utc>) -> Result<Option<String>> {
		let deadline = Instant::now() + (scheduled - Utc::now()).to_std().unwrap_or_default();
		while deadline.saturating_duration_since(Instant::now()) > RETRY {
			tokio::time::sleep(RETRY).await;
			let polled = tokio::time::timeout(RETRY, self.poll()).await;
			if let Some(tier) = self.settle(polled)?.flatten() {
				return Ok(Some(tier));
			}
		}
		tokio::time::sleep_until(deadline).await;
		Ok(None)
	}

	/// Records an outcome, now or before the next request is taken.
	pub(super) async fn finish(&mut self, tier: String, outcome: &'static str) -> Result<()> {
		self.unrecorded = Some((tier, outcome));
		let recorded = tokio::time::timeout(RETRY, self.record()).await;
		self.settle(recorded).map(|_| ())
	}

	async fn poll(&mut self) -> Result<Option<String>> {
		if !self.available().await? {
			return Ok(None);
		}
		self.record().await?;
		self.table.take().await
	}

	/// An operator can install the table or grant it while maintenance runs.
	async fn available(&mut self) -> Result<bool> {
		match self.access {
			Access::Granted => return Ok(true),
			Access::Missing { since } if since.elapsed() < RECHECK => return Ok(false),
			Access::Missing { .. } | Access::Unknown => {}
		}
		let available = self.table.available().await?;
		self.access = if available {
			Access::Granted
		} else {
			self.table.disconnect();
			Access::Missing {
				since: Instant::now(),
			}
		};
		Ok(available)
	}

	async fn record(&mut self) -> Result<()> {
		if let Some((tier, outcome)) = &self.unrecorded {
			self.table.finish(tier, outcome).await?;
			self.unrecorded = None;
		}
		Ok(())
	}

	/// Passes on a lost lease. Any other failure gets another try at the next poll.
	fn settle<R>(
		&mut self,
		attempt: Result<Result<R>, tokio::time::error::Elapsed>,
	) -> Result<Option<R>> {
		match attempt.unwrap_or_else(|elapsed| Err(elapsed.into())) {
			Ok(done) => {
				self.failing = false;
				Ok(Some(done))
			}
			Err(error) if lease_lost(&error) => Err(error),
			Err(error) => {
				self.table.disconnect();
				self.access = Access::Unknown;
				if !std::mem::replace(&mut self.failing, true) {
					eprintln!(
						"Manual Spansh requests are unavailable; retrying beside the schedule: {error:#}"
					);
				}
				Ok(None)
			}
		}
	}
}

/// One change of the status row, which can be written twice.
pub(super) trait Write {
	async fn write(&mut self) -> Result<()>;
	async fn reconnect(&mut self) -> Result<()>;
}

pub(super) struct Status<'a> {
	pub(super) db: &'a mut Connection,
	pub(super) url: Option<&'a str>,
	pub(super) fence: &'a Fence,
	pub(super) chain: &'a Value,
	pub(super) change: Change<'a>,
}

pub(super) enum Change<'a> {
	Begin,
	Finish {
		error: Option<&'a str>,
		next_poll: Option<DateTime<Utc>>,
	},
}

impl Write for Status<'_> {
	async fn write(&mut self) -> Result<()> {
		match self.change {
			Change::Begin => stored::begin(self.db, self.fence, self.chain).await,
			Change::Finish { error, next_poll } => {
				stored::finish(self.db, self.fence, error, self.chain, next_poll).await
			}
		}
	}

	async fn reconnect(&mut self) -> Result<()> {
		*self.db = database::connect(self.url).await?;
		Ok(())
	}
}

/// Writes the status row, with a second try on a new connection. A manual pass goes on
/// without it. The next scheduled pass writes the whole row again.
pub(super) async fn write_status(manual: bool, mut status: impl Write) -> Result<()> {
	let first = tokio::time::timeout(RETRY, status.write()).await;
	let error = match first.unwrap_or_else(|elapsed| Err(elapsed.into())) {
		Err(error) if !lease_lost(&error) => error,
		done => return done,
	};
	eprintln!("Cannot write the Spansh maintenance status; retrying: {error:#}");
	let second = tokio::time::timeout(RETRY, async {
		status.reconnect().await?;
		status.write().await
	})
	.await;
	match second.unwrap_or_else(|elapsed| Err(elapsed.into())) {
		Err(error) if manual && !lease_lost(&error) => {
			eprintln!("The status of a manual Spansh request was not written: {error:#}");
			Ok(())
		}
		done => done,
	}
}

/// Marks an error of the requested dump that ended maintenance, during a shutdown. It
/// must not replace the last error of the schedule in the status row.
#[derive(Debug)]
pub(super) struct ManualPass;

impl std::fmt::Display for ManualPass {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("manual Spansh request")
	}
}

/// Marks the error of a pass if it comes from the requested dump. A pass also ends with
/// the errors of what runs beside it, and those belong in the status row.
pub(super) fn failed_pass(
	manual: bool,
	ended: Option<Ended>,
	error: anyhow::Error,
) -> anyhow::Error {
	let independent = ended == Some(Ended::Failed) || lease_lost(&error);
	// Callers recognize a clean stop by its text.
	if manual && !independent && !is_clean_import_stop(&error) {
		error.context(ManualPass)
	} else {
		error
	}
}

/// The result of maintenance, given how the merge of live messages ended. The failure of
/// a requested dump does not hide the failure of that merge.
pub(super) fn with_live(result: Result<()>, live: Result<()>) -> Result<()> {
	match (result, live) {
		(Err(manual), Err(live)) if manual.is::<ManualPass>() => {
			eprintln!("{manual:#}");
			Err(live)
		}
		(result, live) => result.and(live),
	}
}

pub(super) fn outcome(interrupted: bool, failed: bool, report: &Value) -> &'static str {
	if interrupted {
		"interrupted"
	} else if failed {
		"failed"
	} else if report["result"] == "no newer snapshot" {
		"unchanged"
	} else {
		"completed"
	}
}

/// The state after a manual pass: what the last scheduled pass reported, with the
/// manual report beside it under `manual_request`.
///
/// One tier says nothing about other tiers or archives, so their errors stay until a
/// scheduled pass replaces them. A break in the chain ends only when coverage has moved
/// on from it.
pub(super) fn merge(
	scheduled: &Value,
	tier: &str,
	outcome: &str,
	mut report: Value,
	coverage: Value,
) -> Value {
	let mut state = scheduled.as_object().cloned().unwrap_or_default();
	let broken = state.get("broken_chain").filter(|value| !value.is_null());
	if broken.is_some_and(|broken| broken["previous_end"] != coverage["chain"]["covered_until"]) {
		state.remove("broken_chain");
		if state
			.get("error")
			.and_then(Value::as_str)
			.is_some_and(|error| error.starts_with(spansh_chain::BROKEN))
		{
			state.remove("error");
			state.remove("coverage");
		}
	}
	if let Some(report) = report.as_object_mut() {
		// Both belong to the whole root, not to this request.
		report.remove("broken_chain");
		report.remove("spansh_coverage");
		report.insert("tier".into(), json!(tier));
		report.insert("outcome".into(), json!(outcome));
	}
	state.insert("spansh_coverage".into(), coverage);
	state.insert("manual_request".into(), report);
	Value::Object(state)
}

#[cfg(test)]
mod tests;
