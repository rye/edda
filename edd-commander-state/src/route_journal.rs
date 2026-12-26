//! Route signals from the processed journal prefix, independent of parser checkpoints.
use chrono::{DateTime, FixedOffset};
use serde_json::Value;
use std::collections::VecDeque;

pub const ROUTE_SIGNAL_LIMIT: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteSignalKind {
	Plot,
	Clear,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteSignal {
	pub kind: RouteSignalKind,
	pub sequence: u64,
	pub timestamp: String,
	pub time: DateTime<FixedOffset>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteJournal {
	signals: VecDeque<RouteSignal>,
	truncated: bool,
}

impl RouteJournal {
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
