use crate::event::{Event, is_rfc3339};
use crate::{CORRECTED_PARSER_VERSION, Disposition, Location, Materials, Progress};
use edd_body_context::BodyContextState;
use edd_exploration::{ExplorationState, Opportunity};
use edd_journal_archive::StoredRecord;
use serde_json::Value;

/// Where a commander is, what is around them, and which materials they hold.
///
/// This is what a [`Checkpoint`](crate::Checkpoint) can save, and the only part of a
/// [`Commander`](crate::Commander) that depends on the [parser
/// version](crate#parser-versions). A commander reset clears none of it, but marks all
/// material counts as incomplete: see [When another commander
/// begins](crate#when-another-commander-begins).
#[derive(Debug, Default, Clone)]
pub struct Situation {
	pub(crate) location: Option<Location>,
	pub(crate) materials: Materials,
	pub(crate) exploration: ExplorationState,
	pub(crate) body_context: BodyContextState,
}

impl Situation {
	/// Where the commander last arrived. `None` before the first arrival.
	///
	/// An arrival without a usable position does not change it, so it can be an old
	/// place. The record then has the disposition
	/// [`InvalidLocation`](crate::Disposition::InvalidLocation).
	#[must_use]
	pub fn location(&self) -> Option<&Location> {
		self.location.as_ref()
	}

	/// The address of the system in [`location`](Self::location), as a decimal text.
	/// `None` if there is no location, or the event did not give the address.
	#[must_use]
	pub fn system_address(&self) -> Option<&str> {
		self.location.as_ref()?.system_address.as_deref()
	}

	/// The engineering materials, and how far their counts can be trusted.
	#[must_use]
	pub fn materials(&self) -> &Materials {
		&self.materials
	}

	/// What scans and signals said about the systems that the commander was in. The crate
	/// `edd-exploration` describes it.
	#[must_use]
	pub fn exploration(&self) -> &ExplorationState {
		&self.exploration
	}

	/// The body that the commander is at, and what is known about the bodies of the
	/// current system. The crate `edd-body-context` describes it.
	#[must_use]
	pub fn body_context(&self) -> &BodyContextState {
		&self.body_context
	}

	/// Bodies in the current system that can be landed on, have biological signals, and
	/// were not mapped by the commander.
	///
	/// Empty if there are none, and also if [`system_address`](Self::system_address) is
	/// `None`.
	#[must_use]
	pub fn opportunities(&self) -> Vec<Opportunity> {
		self.system_address()
			.map_or_default(|system| self.exploration.opportunities_for(system))
	}

	/// Reads the next record and moves `progress` past it. `None` means the
	/// record is not JSON.
	pub(crate) fn read(
		&mut self,
		value: Option<&Value>,
		stored: &StoredRecord,
		progress: &mut Progress,
	) -> Disposition {
		let disposition = match value {
			Some(value) if has_invalid_time(value, progress.parser_version) => {
				progress.warn("INVALID_SOURCE_TIMESTAMP");
				self.read_event(&without_time(value), stored, progress)
			}
			Some(value) => self.read_event(value, stored, progress),
			None => {
				progress.malformed_events += 1;
				self.materials
					.invalidate("MALFORMED_JOURNAL_RECORD", progress);
				Disposition::MalformedJson
			}
		};
		progress.processed_through = stored.record.sequence;
		disposition
	}

	fn read_event(
		&mut self,
		value: &Value,
		stored: &StoredRecord,
		progress: &mut Progress,
	) -> Disposition {
		if let Some(event) = Event::new(value, stored) {
			return self.apply(&event, progress);
		}
		progress.malformed_events += 1;
		self.materials.invalidate("MISSING_EVENT_KIND", progress);
		Disposition::MissingEventKind
	}

	fn apply(&mut self, event: &Event<'_>, progress: &mut Progress) -> Disposition {
		self.exploration.apply(event.fields, event.sequence);
		self.body_context.apply_with_receipt(
			event.fields,
			event.sequence,
			Some(event.received_at_unix),
		);
		if let Some(disposition) = self.materials.apply(event, progress) {
			return disposition;
		}
		match event.kind {
			"Location" | "FSDJump" | "CarrierJump" => {
				if let Some(location) = Location::reported_by(event) {
					self.location = Some(location);
					Disposition::ConfirmedLocation
				} else {
					progress.warn("LOCATION_WITHOUT_VALID_POSITION");
					Disposition::InvalidLocation
				}
			}
			"StartJump" | "FSDTarget" | "Fileheader" | "LoadGame" | "Shutdown" | "Commander" => {
				Disposition::IgnoredKnownEvent
			}
			"Scan" | "FSSBodySignals" | "SAASignalsFound" | "SAAScanComplete" => {
				Disposition::ExplorationObservation
			}
			"ApproachBody" | "SupercruiseExit" | "Touchdown" | "LeaveBody" | "Liftoff" => {
				Disposition::BodyContextObservation
			}
			_ => {
				progress.unknown_events += 1;
				// Any event we don't know may change materials.
				self.materials
					.invalidate("UNSUPPORTED_JOURNAL_EVENTS", progress);
				Disposition::UnsupportedEvent
			}
		}
	}
}

/// Checks the time as the journal wrote it, before the body reader's text
/// cleanup can turn a malformed one into a date. Parser 1 did not check.
fn has_invalid_time(value: &Value, parser_version: u32) -> bool {
	parser_version >= CORRECTED_PARSER_VERSION
		&& value.get("timestamp").is_some_and(|time| {
			!time
				.as_str()
				.is_some_and(|time| time.len() <= 64 && is_rfc3339(time))
		})
}

fn without_time(value: &Value) -> Value {
	let mut value = value.clone();
	if let Some(fields) = value.as_object_mut() {
		fields.remove("timestamp");
	}
	value
}
