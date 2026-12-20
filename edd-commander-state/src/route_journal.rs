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

#[derive(Clone, Debug)]
pub struct RouteSignal {
	pub kind: RouteSignalKind,
	pub sequence: u64,
	pub timestamp: String,
	pub time: DateTime<FixedOffset>,
}

#[derive(Default)]
pub struct RouteJournal {
	signals: VecDeque<RouteSignal>,
	pub truncated: bool,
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
}
