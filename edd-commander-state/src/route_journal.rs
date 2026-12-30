//! When the commander plotted a route or cleared it.
//!
//! The journal says only *that* it happened. The systems of the route are in the file
//! `NavRoute.json`, which this crate does not read. Whoever has the file can compare its
//! time with that of a [`RouteSignal`] to see which route was meant.
//!
//! A commander reset does not clear the signals, and lines that can't be read are not
//! counted here.
use chrono::{DateTime, FixedOffset};
use serde_json::Value;
use std::collections::VecDeque;

/// The most signals that a [`RouteJournal`] keeps. The oldest makes room for a new one.
pub const ROUTE_SIGNAL_LIMIT: usize = 128;

/// What happened to the plotted route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteSignalKind {
	/// The commander plotted a route: `NavRoute`.
	Plot,
	/// The route was removed: `NavRouteClear`.
	Clear,
}

/// One time that a route was plotted or cleared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteSignal {
	/// Which of the two it was.
	pub kind: RouteSignalKind,
	/// The [sequence](crate#records-and-their-order) of the record.
	pub sequence: u64,
	/// The time of the event as the game wrote it, in RFC 3339. The same moment as
	/// `time`.
	pub timestamp: String,
	/// The time of the event, to compare it with others.
	pub time: DateTime<FixedOffset>,
}

/// The latest signals, at most [`ROUTE_SIGNAL_LIMIT`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteJournal {
	signals: VecDeque<RouteSignal>,
	truncated: bool,
}

impl RouteJournal {
	/// Applies one journal event. Kinds other than `NavRoute` and `NavRouteClear` change
	/// nothing.
	///
	/// An event without a valid time is left out, and nothing says that it was.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		let kind = match event["event"].as_str() {
			Some("NavRoute") => RouteSignalKind::Plot,
			Some("NavRouteClear") => RouteSignalKind::Clear,
			_ => return,
		};
		let Some(timestamp) = event["timestamp"].as_str().filter(|s| s.len() <= 64) else {
			return;
		};
		let Ok(time) = DateTime::parse_from_rfc3339(timestamp) else {
			return;
		};
		if self.signals.len() == ROUTE_SIGNAL_LIMIT {
			self.signals.pop_front();
			self.truncated = true;
		}
		self.signals.push_back(RouteSignal {
			kind,
			sequence,
			timestamp: timestamp.to_owned(),
			time,
		});
	}

	/// The signals kept, in the order of the journal.
	pub fn signals(&self) -> impl Iterator<Item = &RouteSignal> {
		self.signals.iter()
	}

	/// Whether older signals were dropped to stay within [`ROUTE_SIGNAL_LIMIT`].
	#[must_use]
	pub fn truncated(&self) -> bool {
		self.truncated
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn the_oldest_signal_is_dropped_only_past_the_limit() {
		let mut journal = RouteJournal::default();
		let plot = json!({"event":"NavRoute","timestamp":"2026-01-01T00:00:00Z"});
		let limit = ROUTE_SIGNAL_LIMIT as u64;
		for sequence in 1..=limit {
			journal.apply(&plot, sequence);
		}
		assert_eq!(limit, 128);
		assert!(!journal.truncated());
		assert_eq!(journal.signals().next().unwrap().sequence, 1);

		journal.apply(&plot, limit + 1);
		assert!(journal.truncated());
		assert_eq!(journal.signals().count(), ROUTE_SIGNAL_LIMIT);
		assert_eq!(journal.signals().next().unwrap().sequence, 2);
		assert_eq!(journal.signals().last().unwrap().sequence, limit + 1);
	}
}
