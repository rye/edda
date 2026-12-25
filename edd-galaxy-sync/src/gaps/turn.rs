//! Which day a scheduled pass starts with. A day whose file keeps failing gives
//! way to the days after it and is tried again when its turn comes round.
use super::Report;
use crate::{
	budget::unreadable_for_now, download::NoRoom, import_interrupted, maintenance::Fenced,
};
use anyhow::Result;
use chrono::NaiveDate;
use serde_json::{Value, json};
use std::{
	collections::{BTreeMap, BTreeSet},
	fmt, io,
};

/// What went wrong with one archive, as opposed to the whole pass.
#[derive(Debug)]
pub(super) struct ArchiveFailure {
	pub(super) action: &'static str,
	pub(super) day: NaiveDate,
	pub(super) family: &'static str,
}

impl fmt::Display for ArchiveFailure {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let Self {
			action,
			day,
			family,
		} = self;
		write!(f, "{action} {day} {family} archive")
	}
}

/// The day to blame for an error. A signal, a lost lease, exhausted resources
/// and lost connections say nothing about the day that they interrupted.
pub(super) fn failed_day(error: &anyhow::Error) -> Option<NaiveDate> {
	let day = error.downcast_ref::<ArchiveFailure>()?.day;
	let request = error
		.chain()
		.find_map(|cause| cause.downcast_ref::<reqwest::Error>());
	let elsewhere = match request {
		// The whole site is out of reach. A transfer that breaks or takes too
		// long can be the fault of its file.
		Some(request) => request.is_connect(),
		None => import_interrupted(error) || unreadable_for_now(error) || out_of_resources(error),
	};
	(!elsewhere).then_some(day)
}

/// Whether the lease, the disk or PostgreSQL refused more work.
fn out_of_resources(error: &anyhow::Error) -> bool {
	error.chain().any(|cause| {
		cause.is::<Fenced>()
			|| cause.is::<NoRoom>()
			|| cause.to_string().starts_with("RESOURCE STOP:")
			// The local disk. Contents that cannot be decoded have no OS error.
			|| cause
				.downcast_ref::<io::Error>()
				.is_some_and(|error| error.raw_os_error().is_some())
			|| cause
				.downcast_ref::<sqlx::Error>()
				.and_then(sqlx::Error::as_database_error)
				.and_then(sqlx::error::DatabaseError::code)
				.is_some_and(|code| code.starts_with("53"))
	})
}

/// Kept by the maintenance loop from one pass to the next.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Turn {
	/// The day that had the last turn.
	pub(super) after: Option<NaiveDate>,
	/// The last error of each day that failed since it was last filled.
	pub(super) failed: BTreeMap<NaiveDate, String>,
}

impl Turn {
	/// The eligible days in the order of their turns: those after the last one,
	/// and then the others from the oldest on.
	pub(super) fn order(
		after: Option<NaiveDate>,
		days: impl Iterator<Item = NaiveDate>,
	) -> Vec<NaiveDate> {
		let mut days: Vec<_> = days.collect();
		days.sort_unstable_by_key(|&day| (after.is_some_and(|after| day <= after), day));
		days
	}

	/// Notes how a pass ended. `pending` are the days that still miss receipts.
	pub(super) fn finish(
		&mut self,
		report: &Report,
		result: &Result<()>,
		pending: &BTreeSet<NaiveDate>,
	) {
		match result {
			// The next pass goes on where a hold stopped this one.
			Ok(()) if report.hold.is_some() => {}
			Ok(()) => {
				self.after = report.imported.or(self.after);
				self.failed.retain(|day, _| !report.visited.contains(day));
			}
			Err(error) => {
				if let Some(day) = failed_day(error) {
					self.after = Some(day);
					self.failed.insert(day, format!("{error:#}"));
				}
			}
		}
		self.failed.retain(|day, _| pending.contains(day));
	}

	pub(super) fn failed_days(&self) -> Value {
		self.failed
			.iter()
			.map(|(day, error)| json!({"day":day,"error":error}))
			.collect()
	}
}
