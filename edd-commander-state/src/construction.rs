//! Construction sites for a colony that the commander docked at, and what they still
//! need.
//!
//! At a site, the game writes `ColonisationConstructionDepot` again and again while the
//! commander is docked. Each one is a full *report*: it states every requirement and how
//! much was provided. So the latest report is the whole truth, and nothing is added up
//! here. `ColonisationContribution` only shows that a newer report is
//! [due](Site::awaits_report). It is never subtracted from the requirements.
//!
//! # How to read it
//!
//! - [`Construction::sites`] and [`Construction::site`] give a [`Site`] by the market ID
//!   of its depot, which is the game's ID of the station. A site is known once a usable
//!   report was read.
//! - [`Site::latest`] is its latest report. [`Site::as_of_sequence`] and
//!   [`Site::as_of_time`] go back in its history.
//! - [`Construction::docked`] is where the commander is docked, which can be any station.
//!   A report does not name its station, so [`Site::station`] comes from the docking.
//!
//! The reports are only as new as the commander's last visit. Other players can have
//! delivered since then.
//!
//! Two things differ from the other modules of this crate. A [commander
//! reset](crate#when-another-commander-begins) does not clear the sites. And journal
//! lines that can't be read are not counted, so nothing here tells that a report may have
//! been missed. [`Progress::malformed_events`](crate::Progress::malformed_events) counts
//! them for the whole journal, but does not say where they were.
//!
//! # Example
//!
//! ```
//! use edd_commander_state::construction::Construction;
//! use serde_json::json;
//!
//! let events = [
//!     json!({"event": "Docked", "MarketID": 77, "StationName": "Synthetic depot",
//!         "StarSystem": "Alpha"}),
//!     json!({"event": "ColonisationConstructionDepot", "MarketID": 77,
//!         "timestamp": "3311-01-01T00:00:00Z", "ConstructionProgress": 0.4,
//!         "ResourcesRequired": [{"Name": "$steel_name;", "Name_Localised": "Steel",
//!             "RequiredAmount": 100, "ProvidedAmount": 40}]}),
//! ];
//! let mut construction = Construction::default();
//! for (event, sequence) in events.iter().zip(1..) {
//!     // The record as the server stores it.
//!     let stored = serde_json::from_value(json!({
//!         "received_at_unix": 0,
//!         "record": {"sequence": sequence, "file_id": "synthetic", "byte_offset": 0,
//!             "raw_line": event.to_string(), "event_id": format!("event-{sequence}")},
//!     }))?;
//!     construction.apply(event, &stored);
//! }
//!
//! let site = construction.site(77).unwrap();
//! assert_eq!(
//!     site.station().unwrap().station_name.as_deref(),
//!     Some("Synthetic depot"),
//! );
//! let status = site.latest().unwrap().status();
//! assert_eq!(status.resources[0].name, "steel");
//! assert_eq!(status.total_remaining, Some(60));
//! # Ok::<(), serde_json::Error>(())
//! ```
mod commodity;
mod evidence;
mod site;
mod status;
#[cfg(test)]
mod tests;

pub use commodity::commodity_key;
pub use evidence::Evidence;
pub use site::{Observation, Site, Station};
pub use status::{Resource, Status};

use edd_journal_archive::StoredRecord;
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

/// How much [`Construction`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Sites kept. The one whose latest report is the oldest is dropped for a new one.
	pub sites: usize,
	/// Reports kept over all sites. The oldest are dropped beyond it, but
	/// [`Site::latest`] stays.
	pub observations: usize,
	/// The estimated size of all reports kept, in bytes. The oldest are dropped beyond
	/// it.
	pub bytes: usize,
}

/// The limits of [`Construction::default`], which [`Commander`](crate::Commander) uses:
/// 128 sites, 16,384 reports and 32 MiB.
pub const LIMITS: Limits = Limits {
	sites: 128,
	observations: 16_384,
	bytes: 32 * 1024 * 1024,
};

/// The largest report that is read.
const MAX_REPORT_BYTES: usize = 64 * 1024;
/// Estimated size of a report besides its status.
const REPORT_OVERHEAD_BYTES: usize = 256;

/// The construction sites in one journal, as the events applied so far say.
///
/// See the [module documentation](self) for how to read it.
/// [`Commander::construction`](crate::Commander::construction) gives the one that a
/// [`Journal`](crate::Journal) maintains.
#[derive(Clone, Debug, PartialEq)]
pub struct Construction {
	limits: Limits,
	sites: BTreeMap<u64, Site>,
	docked: Option<Station>,
	/// The sequence and market of each report kept, the oldest first.
	order: VecDeque<(u64, u64)>,
	bytes: usize,
	truncated: bool,
	invalid_reports: u64,
}

impl Default for Construction {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

impl Construction {
	/// Knows no site yet, and keeps no more than the limits. [`Construction::default`]
	/// uses [`LIMITS`].
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			sites: BTreeMap::new(),
			docked: None,
			order: VecDeque::new(),
			bytes: 0,
			truncated: false,
			invalid_reports: 0,
		}
	}

	/// Applies one journal event. Other kinds change nothing.
	///
	/// `stored` is the record of the same event: its sequence, its ID and the time of its
	/// receipt become the [`Evidence`]. Apply the events in the order of the journal. A
	/// report that can't be used is counted in [`Construction::invalid_reports`].
	pub fn apply(&mut self, event: &Value, stored: &StoredRecord) {
		let evidence = || Evidence::new(event, stored);
		match event["event"].as_str().unwrap_or_default() {
			"Docked" => self.dock(event, evidence()),
			"Location" => match event["Docked"].as_bool() {
				Some(true) => self.dock(event, evidence()),
				Some(false) => self.docked = None,
				None => {}
			},
			"Undocked" | "StartJump" | "FSDJump" | "CarrierJump" | "Shutdown" => {
				self.docked = None;
			}
			"ColonisationContribution" => {
				if let Some(site) =
					decimal(&event["MarketID"]).and_then(|id| self.sites.get_mut(&id))
				{
					site.contributed(evidence());
				}
			}
			"ColonisationConstructionDepot" => self.report(event, evidence()),
			_ => {}
		}
	}

	fn dock(&mut self, event: &Value, evidence: Evidence) {
		self.docked = Station::reported_by(event, evidence);
		if let Some(station) = &self.docked
			&& let Some(site) = self.sites.get_mut(&station.market_id)
		{
			site.identify(station.clone());
		}
	}

	fn report(&mut self, event: &Value, evidence: Evidence) {
		let id = decimal(&event["MarketID"]);
		let report = Status::reported_by(event).and_then(|status| {
			let bytes = serde_json::to_vec(&status).map_or(MAX_REPORT_BYTES, |json| json.len())
				+ REPORT_OVERHEAD_BYTES;
			(bytes <= MAX_REPORT_BYTES).then_some((status, bytes))
		});
		let (Some(id), Some((status, bytes))) = (id, report) else {
			self.invalid_reports = self.invalid_reports.saturating_add(1);
			if let Some(site) = id.and_then(|id| self.sites.get_mut(&id)) {
				site.report_was_invalid(evidence);
			}
			return;
		};
		if !self.sites.contains_key(&id) && self.sites.len() >= self.limits.sites {
			self.drop_oldest_site();
		}
		let site = self.sites.entry(id).or_default();
		if let Some(station) = self.docked.as_ref().filter(|at| at.market_id == id) {
			site.identify(station.clone());
		}
		let sequence = evidence.sequence;
		self.bytes -= site.latest().map_or(0, Observation::bytes);
		site.observe(status, evidence, bytes);
		self.order.push_back((sequence, id));
		// Counted as the latest report and as one of the history.
		self.bytes += bytes * 2;
		self.drop_oldest_reports();
	}

	fn drop_oldest_site(&mut self) {
		let oldest = self
			.sites
			.iter()
			.min_by_key(|(_, site)| site.latest().map_or(0, |latest| latest.evidence().sequence))
			.map(|(id, _)| *id);
		if let Some(removed) = oldest.and_then(|id| self.sites.remove(&id)) {
			self.bytes -= removed.bytes();
			self.truncated = true;
		}
	}

	fn drop_oldest_reports(&mut self) {
		while self.order.len() > self.limits.observations || self.bytes > self.limits.bytes {
			let Some((sequence, id)) = self.order.pop_front() else {
				break;
			};
			// The site may have been dropped since, with its reports.
			if let Some(bytes) = self
				.sites
				.get_mut(&id)
				.and_then(|site| site.forget(sequence))
			{
				self.bytes -= bytes;
				self.truncated = true;
			}
		}
	}

	/// The sites with a usable report, by market ID.
	///
	/// Finished and failed sites stay too: see [`Status::construction_complete`] and
	/// [`Status::construction_failed`].
	pub fn sites(&self) -> impl Iterator<Item = (u64, &Site)> {
		self.sites.iter().map(|(id, site)| (*id, site))
	}

	/// One site by the market ID of its depot. `None` if no usable report was read, or if
	/// the site was dropped to stay within the limits.
	#[must_use]
	pub fn site(&self, market_id: u64) -> Option<&Site> {
		self.sites.get(&market_id)
	}

	/// The station that the commander is docked at. It need not be a depot.
	///
	/// `None` if they are not docked, or if it is not known, for example after a carrier
	/// jumped with them.
	#[must_use]
	pub fn docked(&self) -> Option<&Station> {
		self.docked.as_ref()
	}

	/// Whether the limits dropped a site or a report. It stays true from then on.
	#[must_use]
	pub fn truncated(&self) -> bool {
		self.truncated
	}

	/// Reports that were malformed or too large. They changed no requirements.
	#[must_use]
	pub fn invalid_reports(&self) -> u64 {
		self.invalid_reports
	}

	/// The limits that it was made with.
	#[must_use]
	pub fn limits(&self) -> Limits {
		self.limits
	}
}

/// A number that some sources write as text.
fn decimal(value: &Value) -> Option<u64> {
	value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

/// Text to show, without control or invisible formatting characters.
fn label(value: &Value) -> Option<String> {
	let invisible = |c: char| {
		c.is_control()
			|| matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
	};
	Some(
		value
			.as_str()?
			.chars()
			.filter(|c| !invisible(*c))
			.take(128)
			.collect(),
	)
}
