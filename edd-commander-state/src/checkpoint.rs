use crate::{Disposition, Materials, Progress, Situation};
use anyhow::{Result, ensure};
use edd_journal_archive::StoredRecord;
use serde_json::Value;

mod bounds;
mod codec;
mod saved;

pub use bounds::CheckpointBounds;

/// The state that is saved while a journal is read, so that reading can
/// continue from there. It covers only the commander's [`Situation`].
#[derive(Debug, Clone)]
pub struct Checkpoint {
	progress: Progress,
	situation: Situation,
}

impl Checkpoint {
	/// Before the first record.
	#[must_use]
	pub fn new(parser_version: u32) -> Self {
		Self {
			progress: Progress::new(parser_version),
			situation: Situation::default(),
		}
	}

	#[must_use]
	pub fn progress(&self) -> &Progress {
		&self.progress
	}

	#[must_use]
	pub fn situation(&self) -> &Situation {
		&self.situation
	}

	#[must_use]
	pub fn materials(&self) -> &Materials {
		&self.situation.materials
	}

	#[must_use]
	pub fn processed_through(&self) -> u64 {
		self.progress.processed_through
	}

	#[must_use]
	pub fn parser_version(&self) -> u32 {
		self.progress.parser_version
	}

	/// Applies one journal event and moves past its record. `None` means the
	/// record is not JSON.
	///
	/// The caller checks that `stored` is the next record in sequence.
	pub fn advance(&mut self, event: Option<&Value>, stored: &StoredRecord) -> Disposition {
		self.situation.read(event, stored, &mut self.progress)
	}

	/// Forgets everything but the materials, for a caller that only checks
	/// those and must stay small over a long journal.
	pub fn keep_only_materials(&mut self) {
		self.situation = Situation {
			materials: std::mem::take(&mut self.situation.materials),
			..Situation::default()
		};
	}

	/// # Errors
	///
	/// Returns an error if the state is inconsistent or larger than the bounds allow.
	fn ensure_within(&self, bounds: &CheckpointBounds) -> Result<()> {
		bounds.validate()?;
		let progress = &self.progress;
		ensure!(
			progress
				.unknown_events
				.checked_add(progress.malformed_events)
				.is_some_and(|n| n <= progress.processed_through),
			"checkpoint interpretation counters exceed the applied prefix"
		);
		ensure!(
			(1..=65535).contains(&progress.parser_version),
			"checkpoint contains unsupported parser version"
		);
		ensure!(
			progress.warnings.len() <= bounds.max_warning_codes as usize
				&& progress.warnings.iter().all(|code| {
					!code.is_empty()
						&& code.len() <= 128
						&& code.bytes().all(|c| c.is_ascii_uppercase() || c == b'_')
				}),
			"normalized warning checkpoint capacity reached"
		);
		let situation = &self.situation;
		situation
			.materials
			.ensure_within(bounds, progress.processed_through)?;
		ensure!(
			situation.exploration.checkpoint_within_bounds(
				bounds.max_exploration_systems as usize,
				bounds.max_exploration_bodies_per_system as usize
			) && situation.body_context.checkpoint_within_bounds(),
			"normalized exploration/body checkpoint cardinality reached; raw replay input retained"
		);
		ensure!(
			situation.location.as_ref().is_none_or(|location| {
				location.star_pos_ly.iter().all(|axis| axis.is_finite())
					&& location.sequence <= progress.processed_through
			}),
			"checkpoint location is not finite/within its applied prefix"
		);
		Ok(())
	}
}
