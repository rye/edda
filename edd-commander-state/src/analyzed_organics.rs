//! The genera of which the commander completed a sample, by body.
//!
//! A sample of an organism takes several scans. The game writes a `ScanOrganic` for each,
//! and the one with the `ScanType` `Analyse` completes it. Only that one counts here.
//! Selling the data or losing it changes nothing, because the genus stays analyzed.
//!
//! The search for bodies uses this to leave out those that the commander has finished. So
//! bodies and genera have the numbers of the galaxy tables, from the crate
//! `edd-galaxy-model`, and not the names that the journal has.
#[cfg(test)]
mod tests;

use crate::event::starts_over;
use edd_galaxy_model::{address::SystemAddress, vocabulary::BODY_SIGNAL};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// How much an [`AnalyzedOrganics`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
	/// The most bodies. An analysis on a further body is left out, and counted in
	/// [`Omissions::bodies`].
	pub bodies: usize,
}

/// The limits of [`AnalyzedOrganics::default`]: 50,000 bodies. Each needs an analysis of
/// its own, so this is far more than a journal has.
pub const LIMITS: Limits = Limits { bodies: 50_000 };

/// How many analyses may be missing, by reason, since the last commander reset.
///
/// One record counts once. A body can still be complete, for example because the same
/// genus was analyzed there again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omissions {
	/// Analyses without a usable `SystemAddress`, `Body` or `Genus`, and `ScanOrganic`
	/// events without a known `ScanType`.
	pub invalid_events: u64,
	/// Analyses of a genus that the vocabulary of `edd-galaxy-model` does not have.
	pub unknown_genera: u64,
	/// Analyses with a system address or body ID that the galaxy tables can't store.
	pub out_of_range: u64,
	/// Analyses on a body that did not fit [`Limits::bodies`].
	pub bodies: u64,
	/// Journal lines that could not be read as an event.
	pub unreadable_lines: u64,
}

/// The analyzed genera of each body.
///
/// The key is the system address, as the signed number of the galaxy tables, and the
/// game's body ID. The values are codes from `BODY_SIGNAL` in `edd-galaxy-model`, 101 to
/// 199. A body in the map has at least one.
pub type GeneraByBody = BTreeMap<(i64, i16), BTreeSet<i16>>;

/// The genera that the commander analyzed since the last commander reset.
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
	/// An empty state with other limits than [`LIMITS`].
	#[must_use]
	pub fn with_limits(limits: Limits) -> Self {
		Self {
			limits,
			bodies: BTreeMap::new(),
			missed: None,
			omissions: Omissions::default(),
		}
	}

	/// Applies one journal event. Kinds other than `ScanOrganic` and the two of a
	/// commander reset change nothing.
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

	/// Counts a journal line that holds no readable event. It may have been an analysis.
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

	/// What was analyzed on each body.
	#[must_use]
	pub fn bodies(&self) -> &GeneraByBody {
		&self.bodies
	}

	/// Whether an analysis may be missing, for one of the reasons in [`Omissions`]. It
	/// stays true until a commander reset.
	#[must_use]
	pub fn analyses_may_be_missing(&self) -> bool {
		self.missed.is_some()
	}

	/// How many analyses may be missing, by reason.
	#[must_use]
	pub fn omissions(&self) -> Omissions {
		self.omissions
	}

	/// The limits it was created with.
	#[must_use]
	pub fn limits(&self) -> Limits {
		self.limits
	}
}
