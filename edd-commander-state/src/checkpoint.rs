use crate::{Disposition, Materials, Progress, Situation};
use anyhow::{Result, ensure};
use edd_journal_archive::StoredRecord;
use serde_json::Value;

mod bounds;
mod codec;
mod saved;

pub use bounds::CheckpointBounds;

/// The [`Progress`] and the [`Situation`] at one point of a journal, to be saved and
/// loaded.
///
/// It is what a program keeps if it needs the materials and the location, but not the
/// other parts of a [`Commander`](crate::Commander), and doesn't want to read the whole
/// journal again. It works like this:
///
/// 1. Start with [`Checkpoint::new`], or load a saved one with [`Checkpoint::decode`].
/// 2. Give each next record to [`Checkpoint::advance`].
/// 3. Save the bytes from [`Checkpoint::encode`]. Beside them, save their SHA-256 digest,
///    which the caller computes, and the [`REDUCER_VERSION`](crate::REDUCER_VERSION).
///
/// It gives the same `Situation` as a [`Journal`](crate::Journal) with the same records
/// and parser version, with one exception: see [`decode`](Self::decode). The serde
/// implementations use the same JSON as `encode`, but check no limits and no digest.
#[derive(Debug, Clone)]
pub struct Checkpoint {
	progress: Progress,
	situation: Situation,
}

impl Checkpoint {
	/// A checkpoint before the first record.
	///
	/// `parser_version` is one of the [parser versions](crate#parser-versions). It is not
	/// checked: do that with
	/// [`require_supported_versions`](crate::require_supported_versions).
	#[must_use]
	pub fn new(parser_version: u32) -> Self {
		Self {
			progress: Progress::new(parser_version),
			situation: Situation::default(),
		}
	}

	/// How far the journal was read, and what could not be understood on the way.
	#[must_use]
	pub fn progress(&self) -> &Progress {
		&self.progress
	}

	/// Where the commander is, what is around them, and the materials they hold.
	#[must_use]
	pub fn situation(&self) -> &Situation {
		&self.situation
	}

	/// The materials of the [`situation`](Self::situation).
	#[must_use]
	pub fn materials(&self) -> &Materials {
		&self.situation.materials
	}

	/// The sequence of the last record read; 0 before the first.
	#[must_use]
	pub fn processed_through(&self) -> u64 {
		self.progress.processed_through
	}

	/// The version it was created with. It never changes, also not when a newer program
	/// loads it.
	#[must_use]
	pub fn parser_version(&self) -> u32 {
		self.progress.parser_version
	}

	/// Reads a record, and moves [`processed_through`](Self::processed_through) to it.
	///
	/// `event` is the line of `stored` as JSON, or `None` if it is not JSON. The caller
	/// parses it, and checks that `stored` is the next record in sequence. A record that
	/// is left out or read twice gives wrong counts without an error.
	pub fn advance(&mut self, event: Option<&Value>, stored: &StoredRecord) -> Disposition {
		self.situation.read(event, stored, &mut self.progress)
	}

	/// Forgets the [`Situation`] except for the materials, and keeps the [`Progress`].
	///
	/// For a caller that needs only the materials of a long journal, and calls this after
	/// each record so that the rest does not grow.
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
