use super::{Evidence, Status, decimal, label};
use crate::fields::{decimal as as_text, optional_decimal};
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeMap, ops::Bound, sync::Arc};

/// A station as the event that docked the commander there names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Station {
	#[serde(serialize_with = "as_text")]
	pub market_id: u64,
	pub station_name: Option<String>,
	pub system_name: Option<String>,
	#[serde(serialize_with = "optional_decimal")]
	pub system_address: Option<u64>,
	pub evidence: Evidence,
}

impl Station {
	pub(super) fn reported_by(event: &Value, evidence: Evidence) -> Option<Self> {
		Some(Self {
			market_id: decimal(&event["MarketID"])?,
			station_name: label(&event["StationName"]),
			system_name: label(&event["StarSystem"]),
			system_address: decimal(&event["SystemAddress"]),
			evidence,
		})
	}
}

/// One full report of a site. The game repeats it while the commander is docked,
/// so reports that say the same share their status.
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
	evidence: Evidence,
	status: Arc<Status>,
	changed: bool,
	change_sequence: u64,
	bytes: usize,
}

impl Observation {
	#[must_use]
	pub fn evidence(&self) -> &Evidence {
		&self.evidence
	}

	#[must_use]
	pub fn status(&self) -> &Status {
		&self.status
	}

	/// Whether it says something else than the report before it.
	#[must_use]
	pub fn changed(&self) -> bool {
		self.changed
	}

	/// The first of the reports in a row that say the same.
	#[must_use]
	pub fn change_sequence(&self) -> u64 {
		self.change_sequence
	}

	pub(super) fn bytes(&self) -> usize {
		self.bytes
	}
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Site {
	station: Option<Station>,
	latest: Option<Observation>,
	/// The reports kept, by sequence.
	observations: BTreeMap<u64, Observation>,
	/// The same reports by game time in milliseconds, then sequence.
	times: BTreeMap<(i64, u64), u64>,
	reports: u64,
	changes: u64,
	truncated: bool,
	invalid_report: Option<Evidence>,
	latest_contribution: Option<Evidence>,
}

impl Site {
	pub(super) fn identify(&mut self, station: Station) {
		self.station = Some(station);
	}

	pub(super) fn contributed(&mut self, evidence: Evidence) {
		self.latest_contribution = Some(evidence);
	}

	pub(super) fn report_was_invalid(&mut self, evidence: Evidence) {
		self.invalid_report = Some(evidence);
	}

	pub(super) fn observe(&mut self, status: Status, evidence: Evidence, bytes: usize) {
		let sequence = evidence.sequence;
		let same = self
			.latest
			.as_ref()
			.filter(|latest| *latest.status == status)
			.map(|latest| (Arc::clone(&latest.status), latest.change_sequence));
		let changed = same.is_none();
		let (status, change_sequence) = same.unwrap_or_else(|| (Arc::new(status), sequence));
		if let Some(time) = evidence.observed_at_millis() {
			self.times.insert((time, sequence), sequence);
		}
		self.reports = self.reports.saturating_add(1);
		self.changes = self.changes.saturating_add(u64::from(changed));
		self.invalid_report = None;
		let observation = Observation {
			evidence,
			status,
			changed,
			change_sequence,
			bytes,
		};
		self.latest = Some(observation.clone());
		self.observations.insert(sequence, observation);
	}

	/// Drops a report from the history and returns its size.
	pub(super) fn forget(&mut self, sequence: u64) -> Option<usize> {
		let removed = self.observations.remove(&sequence)?;
		if let Some(time) = removed.evidence.observed_at_millis() {
			self.times.remove(&(time, sequence));
		}
		self.truncated = true;
		Some(removed.bytes)
	}

	pub(super) fn bytes(&self) -> usize {
		self.observations
			.values()
			.chain(&self.latest)
			.map(Observation::bytes)
			.sum()
	}

	/// The station, once the commander docked at it.
	#[must_use]
	pub fn station(&self) -> Option<&Station> {
		self.station.as_ref()
	}

	#[must_use]
	pub fn latest(&self) -> Option<&Observation> {
		self.latest.as_ref()
	}

	/// The reports kept, the oldest first.
	pub fn observations(
		&self,
	) -> impl DoubleEndedIterator<Item = &Observation> + ExactSizeIterator {
		self.observations.values()
	}

	/// The reports kept from before a sequence, the oldest first.
	pub fn observations_before(
		&self,
		sequence: u64,
	) -> impl DoubleEndedIterator<Item = &Observation> {
		self.observations
			.range((Bound::Unbounded, Bound::Excluded(sequence)))
			.map(|(_, observation)| observation)
	}

	/// The last report kept up to a sequence.
	#[must_use]
	pub fn as_of_sequence(&self, sequence: u64) -> Option<&Observation> {
		self.latest
			.as_ref()
			.filter(|latest| latest.evidence.sequence <= sequence)
			.or_else(|| {
				self.observations
					.range(..=sequence)
					.next_back()
					.map(|(_, observation)| observation)
			})
	}

	/// The last report kept up to a game time in milliseconds since 1970.
	#[must_use]
	pub fn as_of_time(&self, millis: i64) -> Option<&Observation> {
		self.times
			.range(..=(millis, u64::MAX))
			.next_back()
			.and_then(|(_, sequence)| self.observations.get(sequence))
			.into_iter()
			.chain(self.latest.as_ref().filter(|latest| {
				latest
					.evidence
					.observed_at_millis()
					.is_some_and(|time| time <= millis)
			}))
			.max_by_key(|seen| (seen.evidence.observed_at_millis(), seen.evidence.sequence))
	}

	/// Every report, also those not kept.
	#[must_use]
	pub fn reports(&self) -> u64 {
		self.reports
	}

	/// The reports that said something else than the one before.
	#[must_use]
	pub fn changes(&self) -> u64 {
		self.changes
	}

	/// Whether the limits left out a report.
	#[must_use]
	pub fn truncated(&self) -> bool {
		self.truncated
	}

	/// An unusable report that is newer than the latest one.
	#[must_use]
	pub fn invalid_report(&self) -> Option<&Evidence> {
		self.invalid_report.as_ref()
	}

	#[must_use]
	pub fn latest_contribution(&self) -> Option<&Evidence> {
		self.latest_contribution.as_ref()
	}

	/// Whether something was delivered since the latest report.
	#[must_use]
	pub fn awaits_report(&self) -> bool {
		self.latest_contribution
			.as_ref()
			.is_some_and(|contribution| {
				self.latest
					.as_ref()
					.is_none_or(|latest| contribution.sequence > latest.evidence.sequence)
			})
	}
}
