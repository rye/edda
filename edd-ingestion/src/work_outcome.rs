//! What happened to a job.
use anyhow::Result;
use edd_catalog::ImportReceipt;
use serde::Serialize;
use serde_json::{Value, json};

/// The answer to a request for systems.
///
/// As JSON it has the `status` `accepted` or `coalesced` beside the fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Enqueued {
	/// There is a new job for the request.
	Accepted {
		/// The new job.
		job_id: String,
	},
	/// A job for the same systems and tier existed, and now covers this request too.
	Coalesced {
		/// The job that existed before.
		job_id: String,
		/// Whether the job starts over, for example because the request asks for more. If it
		/// is false, a job that is complete or failed stays so.
		reopened: bool,
	},
}
impl Enqueued {
	/// The job that now covers the request.
	#[must_use]
	pub fn job_id(&self) -> &str {
		match self {
			Self::Accepted { job_id } | Self::Coalesced { job_id, .. } => job_id,
		}
	}
}

/// A job whose systems are now in the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedWork {
	/// The job.
	pub job_id: String,
	/// The [`Lease::fence`](crate::Lease::fence) of the attempt.
	pub fence: i64,
	/// What the merge did, for example how many systems it merged.
	///
	/// The database keeps it with the job.
	pub checkpoint: ImportReceipt,
}

/// An attempt that ended without changing the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StoppedWork {
	/// The job.
	pub job_id: String,
	/// The [`Lease::fence`](crate::Lease::fence) of the attempt.
	pub fence: i64,
	/// What happens to the job now.
	pub state: StoppedState,
	/// The code that was given to [`retry`](crate::retry).
	pub error_code: String,
	/// How long the job waits before the next attempt, in seconds. It means nothing if the
	/// job failed.
	pub backoff_seconds: i32,
}

/// The state of a job after a [`StoppedWork`] attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StoppedState {
	/// No more attempts.
	Failed,
	/// The job is tried again after a pause.
	RetryWait,
	/// The source is missing. The job waits for another one, or for the same one to be
	/// registered again.
	WaitingForSource,
}
impl StoppedState {
	/// The name in the database.
	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Failed => "failed",
			Self::RetryWait => "retry_wait",
			Self::WaitingForSource => "waiting_for_source",
		}
	}
}

/// What one step of a worker did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkOutcome {
	/// No job could be claimed.
	///
	/// None was ready, none of the first 32 ready ones had a source, or two jobs were already
	/// leased.
	Idle,
	/// The admission refuses new leases, for example `resource_observation_stale`.
	///
	/// The text is the [`ResourceAdmission::reason`](crate::ResourceAdmission::reason), or
	/// `resource_unavailable` for a reason that this version doesn't know.
	ResourcePaused(&'static str),
	/// A job was merged.
	Complete(CompletedWork),
	/// A job was claimed, but the attempt failed.
	Stopped(StoppedWork),
}
impl WorkOutcome {
	/// The outcome as JSON, as the command line of the worker prints it.
	///
	/// `state` is `idle`, `complete` or a [`StoppedState`]. A pause of the admission has the
	/// state `idle` too, but with `resource_paused` and the `reason`.
	///
	/// # Errors
	/// Returns an error if the outcome cannot be written as JSON.
	pub fn report(&self) -> Result<Value> {
		Ok(match self {
			Self::Idle => json!({"state": "idle"}),
			Self::ResourcePaused(reason) => json!({
				"state": "idle",
				"reason": reason,
				"resource_paused": true,
				"lease_acquired": false,
			}),
			Self::Complete(CompletedWork {
				job_id,
				fence,
				checkpoint,
			}) => json!({
				"job_id": job_id,
				"fence": fence,
				"state": "complete",
				"checkpoint": serde_json::to_value(checkpoint)?,
			}),
			Self::Stopped(work) => serde_json::to_value(work)?,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_pause_is_reported_as_idle_with_its_reason() -> Result<()> {
		assert_eq!(
			WorkOutcome::Idle.report()?.to_string(),
			r#"{"state":"idle"}"#
		);
		assert_eq!(
			WorkOutcome::ResourcePaused("resource_source_cap")
				.report()?
				.to_string(),
			r#"{"lease_acquired":false,"reason":"resource_source_cap","resource_paused":true,"state":"idle"}"#
		);
		Ok(())
	}

	#[test]
	fn a_stopped_attempt_is_reported_with_its_state() -> Result<()> {
		let stopped = WorkOutcome::Stopped(StoppedWork {
			job_id: "job".into(),
			fence: 2,
			state: StoppedState::WaitingForSource,
			error_code: "source_missing".into(),
			backoff_seconds: 4,
		});
		assert_eq!(
			stopped.report()?.to_string(),
			r#"{"backoff_seconds":4,"error_code":"source_missing","fence":2,"job_id":"job","state":"waiting_for_source"}"#
		);
		for state in [
			StoppedState::Failed,
			StoppedState::RetryWait,
			StoppedState::WaitingForSource,
		] {
			assert_eq!(serde_json::to_value(state)?, state.as_str());
		}
		Ok(())
	}

	#[test]
	fn the_answer_to_a_request_names_its_status() -> Result<()> {
		let accepted = Enqueued::Accepted {
			job_id: "job".into(),
		};
		assert_eq!(
			serde_json::to_value(&accepted)?,
			json!({"job_id": "job", "status": "accepted"})
		);
		let coalesced = Enqueued::Coalesced {
			job_id: "job".into(),
			reopened: true,
		};
		assert_eq!(
			serde_json::to_value(&coalesced)?,
			json!({"job_id": "job", "status": "coalesced", "reopened": true})
		);
		Ok(())
	}
}
