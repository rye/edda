//! Manual requests for a daily, weekly or monthly dump. They wait in the database and are
//! taken one after another between scheduled passes.
//!
//! They are optional. Nothing that goes wrong with them may end the schedule or replace
//! what the last scheduled pass reported. Only a lost lease ends maintenance.
use super::{
	Ended, RETRY,
	cycle::ALREADY_IMPORTED,
	database::{self, Connection, Fence, Fenced, Lost, maintenance as stored},
};
use crate::{
	artifact_kind::ArtifactKind, database::Cause, download::NoRoom,
	interrupt::is_clean_import_stop, spansh_chain,
};
use anyhow::Result;
use chrono::{DateTime, Utc};
use edd_galaxy::storage_limit::ResourceStop;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

/// How long to wait before looking again for a table that is absent or not granted.
const RECHECK: Duration = Duration::from_secs(60);

fn lease_lost(error: &anyhow::Error) -> bool {
	error.is::<Fenced>() || error.is::<Lost>()
}

/// Why a request failed. The dashboard shows the code, so it says nothing about this
/// computer. The worker's log has the whole error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
	NoBaseline,
	/// The import of a pinned month has to end first.
	MonthPending,
	Gap,
	CheckFailed,
	DownloadFailed,
	NoSpace,
	ImportFailed,
}

impl Reason {
	pub(super) fn code(self) -> &'static str {
		match self {
			Self::NoBaseline => "no_baseline",
			Self::MonthPending => "month_pending",
			Self::Gap => "gap",
			Self::CheckFailed => "check_failed",
			Self::DownloadFailed => "download_failed",
			Self::NoSpace => "no_space",
			Self::ImportFailed => "import_failed",
		}
	}

	fn of(error: &anyhow::Error) -> Self {
		if error.is::<ResourceStop>()
			|| error.is::<NoRoom>()
			|| Cause::of(error) == Some(Cause::OutOfResources)
		{
			return Self::NoSpace;
		}
		error.downcast_ref().copied().unwrap_or(Self::ImportFailed)
	}
}

impl std::fmt::Display for Reason {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(match self {
			Self::NoBaseline => "a requested dump needs dumps before it that are imported",
			Self::MonthPending => "a pinned month import has to end first",
			Self::Gap => "the requested dump would leave a gap in the coverage",
			Self::CheckFailed => "the site could not be asked for its latest dump",
			Self::DownloadFailed => "the dump could not be downloaded",
			Self::NoSpace => "there is too little space",
			Self::ImportFailed => "the dump could not be imported",
		})
	}
}

impl std::error::Error for Reason {}

/// How a request ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
	Completed,
	/// The database had the dump already.
	Unchanged,
	Failed(Reason),
	/// The worker had to stop.
	Interrupted,
}

impl Outcome {
	pub(crate) const fn name(self) -> &'static str {
		match self {
			Self::Completed => "completed",
			Self::Unchanged => "unchanged",
			Self::Failed(_) => "failed",
			Self::Interrupted => "interrupted",
		}
	}

	/// The code of the reason why it failed.
	pub(crate) fn reason(self) -> Option<&'static str> {
		match self {
			Self::Failed(reason) => Some(reason.code()),
			Self::Completed | Self::Unchanged | Self::Interrupted => None,
		}
	}

	/// The log is the only place that has the whole error for good.
	pub(super) fn log(self, tier: ArtifactKind, error: Option<&anyhow::Error>) {
		if let Some(error) = error {
			eprintln!(
				"warning: the requested import of the Spansh {tier} dump ended as {}: {error:#}",
				self.name()
			);
		}
	}
}

/// The request table, as the holder of the lease uses it.
pub(super) trait Table {
	/// Whether the table is there and this login may use it.
	async fn available(&mut self) -> Result<bool>;
	/// Puts the request that a former holder left running back into the queue, or ends it
	/// if that has happened too often.
	async fn interrupt(&mut self) -> Result<()>;
	async fn take(&mut self) -> Result<Option<ArtifactKind>>;
	async fn finish(&mut self, tier: ArtifactKind, outcome: Outcome) -> Result<()>;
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

	async fn take(&mut self) -> Result<Option<ArtifactKind>> {
		let fence = self.fence;
		stored::take_request(self.db().await?, fence).await
	}

	async fn finish(&mut self, tier: ArtifactKind, outcome: Outcome) -> Result<()> {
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
	unrecorded: Option<(ArtifactKind, Outcome)>,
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

	/// Settles what a former holder left running. Without this, such a request looks alive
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
	pub(super) async fn wait(&mut self, scheduled: DateTime<Utc>) -> Result<Option<ArtifactKind>> {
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
	pub(super) async fn finish(&mut self, tier: ArtifactKind, outcome: Outcome) -> Result<()> {
		self.unrecorded = Some((tier, outcome));
		let recorded = tokio::time::timeout(RETRY, self.record()).await;
		self.settle(recorded).map(|_| ())
	}

	async fn poll(&mut self) -> Result<Option<ArtifactKind>> {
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
		if let Some((tier, outcome)) = self.unrecorded {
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
						"warning: requests for Spansh dumps cannot be handled; the schedule goes on, and this is tried again: {error:#}"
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
	eprintln!(
		"warning: the status of the Spansh maintenance could not be written; trying again: {error:#}"
	);
	let second = tokio::time::timeout(RETRY, async {
		status.reconnect().await?;
		status.write().await
	})
	.await;
	match second.unwrap_or_else(|elapsed| Err(elapsed.into())) {
		Err(error) if manual && !lease_lost(&error) => {
			eprintln!(
				"warning: the status of a requested Spansh import could not be written: {error:#}"
			);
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
			eprintln!("error: {manual:#}");
			Err(live)
		}
		(result, live) => result.and(live),
	}
}

pub(super) fn outcome(interrupted: bool, error: Option<&anyhow::Error>, report: &Value) -> Outcome {
	let had_it = report["result"] == ALREADY_IMPORTED || report["merged_elsewhere"] == true;
	match error {
		_ if interrupted => Outcome::Interrupted,
		Some(error) => Outcome::Failed(Reason::of(error)),
		None if had_it => Outcome::Unchanged,
		None => Outcome::Completed,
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
	tier: ArtifactKind,
	outcome: Outcome,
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
		report.insert("outcome".into(), json!(outcome.name()));
		report.insert("reason".into(), json!(outcome.reason()));
	}
	state.insert("spansh_coverage".into(), coverage);
	state.insert("manual_request".into(), report);
	Value::Object(state)
}

#[cfg(test)]
mod tests;
