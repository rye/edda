//! Messages whose own data the database refuses. Reading such a message again
//! gives the same answer, so the worker holds it and continues.
//!
//! One faulty constraint or index would refuse good messages in the same way.
//! [`crate::checkpoint::Worker`] therefore records nothing of a run of refusals
//! until the database accepts a message, and stops at [`MAX_RUN`].
use serde_json::Value;

/// Refusals without an accepted message in between that stop the worker.
/// Nothing of the run is recorded by then, so a larger bound costs only reading
/// the run again, while a small one lets a burst from one faulty sender stop
/// projection. At a feed rate of 25 messages a second this is four seconds.
pub(crate) const MAX_RUN: u32 = 100;
/// Outcomes held back for an undecided run. A narrow scope can go without an
/// accepted message for hours, and the ACK must not wait that long.
pub(crate) const MAX_HELD_BACK: usize = 10_000;

/// Whether a worker report says that the database refused the message.
pub(crate) fn is_refused(report: &Value) -> bool {
	report["sqlstate"].is_string()
}

/// Whether a worker report says that the database accepted the data of the
/// message. Messages that are not merged say nothing about the database.
pub(crate) fn is_accepted(report: &Value) -> bool {
	report["report"]["report"]["ignored"] == false
}

#[cfg(test)]
mod tests;
