use super::{Evidence, Status, decimal, label};
use crate::fields::{decimal as as_text, optional_decimal};
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeMap, ops::Bound, sync::Arc};

/// A station as the event that docked the commander there names it.
///
/// The names have no control characters or invisible ones, and at most 128 characters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Station {
	/// The game's ID of the station. Text in JSON.
	#[serde(serialize_with = "as_text")]
	pub market_id: u64,
	/// Its name. `None` if the event has none.
	pub station_name: Option<String>,
	/// The name of its system. `None` if the event has none.
	pub system_name: Option<String>,
	/// The game's ID of the system. `None` if the event has none. Text in JSON.
	#[serde(serialize_with = "optional_decimal")]
	pub system_address: Option<u64>,
	/// The event that docked the commander there, or a `Location` that found them docked.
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

/// One full report of a site, and how it relates to the one before.
///
/// The game repeats a report while the commander is docked, so most say the same as the
/// one before.
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
	evidence: Evidence,
	status: Arc<Status>,
	changed: bool,
	change_sequence: u64,
	bytes: usize,
}

impl Observation {
	/// The record of the report.
	#[must_use]
	pub fn evidence(&self) -> &Evidence {
		&self.evidence
	}

	/// What the report says.
	#[must_use]
	pub fn status(&self) -> &Status {
		&self.status
	}

	/// Whether it says something else than the report before it. True for the first one
	/// of a site.
	#[must_use]
	pub fn changed(&self) -> bool {
		self.changed
	}

	/// The sequence of the first record in an unbroken row of reports that say the same
	/// as this one. If [`Observation::changed`], it is its own.
	#[must_use]
	pub fn change_sequence(&self) -> u64 {
		self.change_sequence
	}

	pub(super) fn bytes(&self) -> usize {
		self.bytes
	}
}

/// What is known of one construction site: its reports and its station.
///
/// [`Construction`](super::Construction) makes and updates it. The
/// [limits](super::Limits) can drop older reports, but not the latest.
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

	/// The station, from the last time that the commander docked there. `None` if no such
	/// event was captured.
	#[must_use]
	pub fn station(&self) -> Option<&Station> {
		self.station.as_ref()
	}

	/// The latest report. A site from a [`Construction`](super::Construction) always has
	/// one.
	#[must_use]
	pub fn latest(&self) -> Option<&Observation> {
		self.latest.as_ref()
	}

	/// The reports kept, in the order of the journal.
	pub fn observations(
		&self,
	) -> impl DoubleEndedIterator<Item = &Observation> + ExactSizeIterator {
		self.observations.values()
	}

	/// The reports kept from before a record, in the order of the journal. The one with
	/// this sequence is not included.
	pub fn observations_before(
		&self,
		sequence: u64,
	) -> impl DoubleEndedIterator<Item = &Observation> {
		self.observations
			.range((Bound::Unbounded, Bound::Excluded(sequence)))
			.map(|(_, observation)| observation)
	}

	/// The last report kept up to and including a record. `None` if there is none.
	///
	/// An older report may have been dropped: see [`Site::truncated`].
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

	/// The last report kept up to and including a time, in milliseconds since 1970.
	///
	/// It goes by the game's time, which need not grow with the order of the journal. A
	/// report without a usable time is never found. `None` if there is none, as for
	/// [`Site::as_of_sequence`].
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

	/// How many usable reports were read, also those not kept.
	#[must_use]
	pub fn reports(&self) -> u64 {
		self.reports
	}

	/// How many of the reports said something else than the one before. The first one
	/// counts.
	#[must_use]
	pub fn changes(&self) -> u64 {
		self.changes
	}

	/// Whether the limits dropped a report of this site.
	#[must_use]
	pub fn truncated(&self) -> bool {
		self.truncated
	}

	/// The last report that could not be used, if it is newer than the latest usable one.
	/// The site may have changed then.
	#[must_use]
	pub fn invalid_report(&self) -> Option<&Evidence> {
		self.invalid_report.as_ref()
	}

	/// The last `ColonisationContribution` of the commander at this site. `None` if none
	/// was captured since the first report.
	#[must_use]
	pub fn latest_contribution(&self) -> Option<&Evidence> {
		self.latest_contribution.as_ref()
	}

	/// Whether the commander delivered something after the latest report, so that it is
	/// out of date.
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
