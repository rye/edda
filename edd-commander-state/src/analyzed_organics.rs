//! The genera that the commander analyzed on each body, from `ScanOrganic`
//! journal events with `ScanType` `Analyse`.
//!
//! `Log` and `Sample` are unfinished steps and count for nothing. Selling the
//! data, or losing it, does not undo an analysis, so neither changes anything
//! here.
//!
//! Built from the processed journal prefix, independent of parser checkpoints.
#[cfg(test)]
mod tests;

use crate::event::starts_over;
use edd_galaxy_model::{address::SystemAddress, vocabulary::BODY_SIGNAL};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// Bodies kept. Each needs an analysis of its own, so this is far more than a
	/// journal has.
	pub bodies: usize,
}

pub const LIMITS: Limits = Limits { bodies: 50_000 };

/// Counts since the last commander reset. Each is an analysis that may be
/// missing here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Analyses without a readable `SystemAddress`, `Body` or `Genus`.
	pub invalid_events: u64,
	/// Genera that the galaxy vocabulary does not know.
	pub unknown_genera: u64,
	/// System addresses or body IDs that no galaxy body can have.
	pub out_of_range: u64,
	/// Bodies left out because the bound was full.
	pub bodies: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

/// The codes in `BODY_SIGNAL` of the genera analyzed on a body, by the system
/// address as the galaxy tables store it and the body ID.
pub type GeneraByBody = BTreeMap<(i64, i16), BTreeSet<i16>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnalyzedOrganics {
	limits: Limits,
	bodies: GeneraByBody,
	/// The latest record that may have held an analysis which is missing here.
	missed: Option<u64>,
	omissions: Omissions,
}

impl Default for AnalyzedOrganics {
	fn default() -> Self {
		Self::with_limits(LIMITS)
	}
}

impl AnalyzedOrganics {
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			bodies: BTreeMap::new(),
			missed: None,
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event. Other kinds change nothing.
	pub fn apply(&mut self, event: &Value, sequence: u64) {
		match event["event"].as_str() {
			Some("ScanOrganic") => match event["ScanType"].as_str() {
				Some("Analyse") => {
					if let Err(omission) = self.analyze(event) {
						*omission += 1;
						self.missed = Some(sequence);
					}
				}
				Some("Log" | "Sample") => {}
				_ => {
					self.omissions.invalid_events += 1;
					self.missed = Some(sequence);
				}
			},
			// Another commander, or the same one starting over, analyzed nothing yet.
			Some(kind) if starts_over(kind) => *self = Self::with_limits(self.limits),
			Some(_) => {}
			None => self.unreadable_line(sequence),
		}
	}

	/// Counts a journal line that holds no readable event. It may have been an
	/// analysis.
	pub fn unreadable_line(&mut self, sequence: u64) {
		self.omissions.unreadable_lines += 1;
		self.missed = Some(sequence);
	}

	/// Returns the count that an unusable analysis belongs to.
	fn analyze(&mut self, event: &Value) -> Result<(), &mut u64> {
		let (Some(address), Some(body), Some(genus)) = (
			event["SystemAddress"].as_u64(),
			event["Body"].as_u64(),
			event["Genus"]
				.as_str()
				.filter(|text| !text.trim().is_empty()),
		) else {
			return Err(&mut self.omissions.invalid_events);
		};
		let (Some(address), Ok(body)) = (SystemAddress::new(address), i16::try_from(body)) else {
			return Err(&mut self.omissions.out_of_range);
		};
		// BODY_SIGNAL also names minerals and signal kinds. Only 101–199 are genera.
		let Some(genus @ 101..=199) = BODY_SIGNAL.code(genus) else {
			return Err(&mut self.omissions.unknown_genera);
		};
		let key = (address.to_i64(), body);
		if !self.bodies.contains_key(&key) && self.bodies.len() >= self.limits.bodies {
			return Err(&mut self.omissions.bodies);
		}
		self.bodies.entry(key).or_default().insert(genus);
		Ok(())
	}

	#[must_use]
	pub fn bodies(&self) -> &GeneraByBody {
		&self.bodies
	}

	/// Whether an analysis may be missing from the records applied so far.
	#[must_use]
	pub fn analyses_may_be_missing(&self) -> bool {
		self.missed.is_some()
	}

	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}

	#[must_use]
	pub fn limits(&self) -> Limits {
		self.limits
	}
}
