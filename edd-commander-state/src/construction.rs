//! Construction depots that the commander docked at, from full
//! `ColonisationConstructionDepot` reports.
//!
//! A report states every requirement, so the latest one is the whole truth.
//! `ColonisationContribution` only shows that a newer report is due. It never
//! subtracts from the requirements a second time.
//!
//! Built from the processed journal prefix, independent of parser checkpoints.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Sites kept. The one with the oldest report goes first.
	pub sites: usize,
	/// Reports kept over all sites. The latest report of each site stays.
	pub observations: usize,
	/// Estimated size of the reports kept.
	pub bytes: usize,
}

pub const LIMITS: Limits = Limits {
	sites: 128,
	observations: 16_384,
	bytes: 32 * 1024 * 1024,
};

/// The largest report that is read.
const MAX_REPORT_BYTES: usize = 64 * 1024;
/// Estimated size of a report besides its status.
const REPORT_OVERHEAD_BYTES: usize = 256;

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

	/// The sites with a report, by market ID.
	pub fn sites(&self) -> impl Iterator<Item = (u64, &Site)> {
		self.sites.iter().map(|(id, site)| (*id, site))
	}

	#[must_use]
	pub fn site(&self, market_id: u64) -> Option<&Site> {
		self.sites.get(&market_id)
	}

	/// The station that the commander is docked at. It need not be a depot.
	#[must_use]
	pub fn docked(&self) -> Option<&Station> {
		self.docked.as_ref()
	}

	/// Whether the limits left out a site or a report.
	#[must_use]
	pub fn truncated(&self) -> bool {
		self.truncated
	}

	/// Reports that were malformed or too large. They changed no requirements.
	#[must_use]
	pub fn invalid_reports(&self) -> u64 {
		self.invalid_reports
	}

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
