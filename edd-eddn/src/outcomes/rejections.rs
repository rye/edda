//! A bounded view of retained rejections, including ledgers written before
//! rejection categories existed. The error text never leaves this module.
use super::Ledger;
use anyhow::Result;
use std::collections::BTreeSet;

/// Only recognized diagnostics emitted by the EDDN reader have a public code.
/// Unknown errors may contain arbitrary strings from a message or database.
pub(super) fn category(schema: &str, error: Option<&str>) -> Option<&'static str> {
	let detail = error?.strip_prefix(schema)?.strip_prefix(": ")?;
	Some(match detail {
		"the position is outside the cube of the system address" => "position_address_mismatch",
		"the name is of another system" => "name_address_mismatch",
		"the message has no system position" => "missing_position",
		"the message has no system address" => "missing_address",
		"not a system address" => "invalid_address",
		"the message has no system name" | "the system name is blank" => "missing_system_name",
		"the message has no time" => "missing_time",
		"the body has no ID" => "missing_body_id",
		"the station has no market ID" => "missing_market_id",
		"the carrier has no market ID" => "missing_carrier_market_id",
		"the organism has no species" => "missing_species",
		"a material has no price" => "missing_price",
		"a material has no quantity" => "missing_quantity",
		"a negative offer" => "negative_offer",
		"a material is there twice" => "duplicate_material",
		"a material has no name" => "missing_material_name",
		"the name of a material is too long" => "long_material_name",
		// The reader quotes the supplied timestamp. Never include that value.
		text if text.starts_with("invalid time \"") && text.ends_with('"') => "invalid_time",
		"the codex entry has no ID" => "missing_codex_id",
		"conflicting Codex system names" => "conflicting_system_names",
		_ => return None,
	})
}

/// A rejected message that is still held, for a report about what goes wrong.
///
/// It never has the text of the error, which can contain anything from a message.
#[derive(Debug)]
pub struct Rejection {
	/// The number of the message in the queue.
	pub sequence: u64,
	/// When the outcome was recorded, in Unix seconds by the clock of the worker.
	pub recorded_at: i64,
	/// The schema of the message, as in [`Entry::schema`](super::Entry::schema).
	pub schema: Option<String>,
	/// The event of the message, as in [`Entry::event`](super::Entry::event).
	pub event: Option<String>,
	/// A fixed code for the error, for example `missing_time`. `None` if the error has no code.
	pub reason: Option<&'static str>,
}

// Stay well within the worker status JSON budget, independently of kind truncation.
const LIMIT: usize = 12;
const PAGE: i64 = 1024;

/// Finds the newest rejected messages in a [`Ledger`], a part at a time.
///
/// A long ledger is not searched in one go, so keep one `RejectionSample` and call
/// [`read`](Self::read) again from time to time. The sample can grow with each call.
#[derive(Debug, Default)]
pub struct RejectionSample {
	before: Option<i64>,
	known: BTreeSet<i64>,
}

impl RejectionSample {
	/// Returns the number of all held rejections, and up to twelve of them with the highest
	/// sequence first.
	///
	/// # Errors
	/// Returns an error if the ledger cannot be read.
	pub fn read(&mut self, ledger: &Ledger) -> Result<(u64, Vec<Rejection>)> {
		let tx = ledger.db.unchecked_transaction()?;
		let (count, newest): (u64, i64) = tx.query_row(
			"SELECT coalesce(sum(held), 0), coalesce(max(last_sequence), 0)
			 FROM kind WHERE classification = 'rejected' AND held > 0",
			[],
			|r| Ok((r.get(0)?, r.get(1)?)),
		)?;
		if count == 0 {
			*self = Self::default();
			return Ok((0, Vec::new()));
		}

		// Start at each kind's high-water mark so even an old isolated
		// rejection behind many unsupported messages appears immediately.
		let mut candidates = self.known.clone();
		let mut latest = tx.prepare_cached(
			"SELECT last_sequence FROM kind WHERE classification = 'rejected' AND held > 0
			 ORDER BY last_sequence DESC LIMIT ?1",
		)?;
		for row in latest.query_map([LIMIT], |r| r.get::<_, i64>(0))? {
			candidates.insert(row?);
		}
		// All known sequences are rechecked below. If one disappeared and
		// another took its place, resume the search at the next heartbeat.
		let mut next = None;
		if self.known.len() as u64 != count {
			let mut page = tx.prepare_cached(
				"SELECT sequence, classification = 'rejected' FROM held
				 WHERE sequence <= ?1 ORDER BY sequence DESC LIMIT ?2",
			)?;
			for row in page.query_map([self.before.unwrap_or(newest).min(newest), PAGE], |r| {
				Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?))
			})? {
				let (sequence, rejected) = row?;
				if rejected {
					candidates.insert(sequence);
				}
				next = Some(sequence - 1);
			}
		}

		// Replay or discard may have removed any candidate, including a
		// kind's last sequence. Never reuse details from a prior snapshot.
		let mut details = tx.prepare_cached(
			"SELECT h.schema, h.reason, h.recorded_at, nullif(k.schema, ''), nullif(k.event, '')
			 FROM held h JOIN kind k ON k.id = h.kind
			 WHERE h.sequence = ?1 AND h.classification = 'rejected'",
		)?;
		let mut sample = Vec::new();
		self.known.clear();
		for sequence in candidates.into_iter().rev() {
			let mut rows = details.query([sequence])?;
			if let Some(row) = rows.next()? {
				let schema: Option<String> = row.get(0)?;
				let error: Option<String> = row.get(1)?;
				sample.push(Rejection {
					sequence: sequence.unsigned_abs(),
					recorded_at: row.get(2)?,
					reason: category(schema.as_deref().unwrap_or_default(), error.as_deref()),
					// Respect the public kind's overflow bucket.
					schema: row.get(3)?,
					event: row.get(4)?,
				});
				self.known.insert(sequence);
				if sample.len() == LIMIT {
					break;
				}
			}
		}
		self.before = next;
		Ok((count, sample))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::outcomes::{
		Classification::{Applied, Rejected, UnsupportedEvent},
		tests::entry,
	};

	#[test]
	fn sparse_history_fills_in_and_replay_and_discard_remove_details() -> Result<()> {
		let mut ledger = Ledger::empty()?;
		let mut sample = RejectionSample::default();
		let end = PAGE.unsigned_abs() + 2;
		let mut entries: Vec<_> = (2..end).map(|n| entry(n, UnsupportedEvent)).collect();
		entries.push(entry(1, Rejected));
		entries.push(entry(end, Rejected));
		ledger.commit(&entries)?;
		let before = ledger.totals()?;
		let (count, rows) = sample.read(&ledger)?;
		assert_eq!((count, rows.len(), rows[0].sequence), (2, 1, end));
		let (_, rows) = sample.read(&ledger)?;
		assert_eq!(rows[1].sequence, 1);
		assert_eq!(before, ledger.totals()?);
		ledger.commit(&[entry(end, Applied)])?;
		let (count, rows) = sample.read(&ledger)?;
		assert_eq!((count, rows.len(), rows[0].sequence), (1, 1, 1));
		ledger.release(&[1])?;
		let (count, rows) = sample.read(&ledger)?;
		assert_eq!((count, rows.len()), (0, 0));
		Ok(())
	}

	#[test]
	fn sample_is_bounded_even_for_rejections_with_no_new_count() -> Result<()> {
		let mut ledger = Ledger::empty()?;
		ledger.commit(&[entry(20, Applied)])?;
		ledger.commit(&(1..=20).map(|n| entry(n, Rejected)).collect::<Vec<_>>())?;
		assert_eq!(ledger.totals()?.counts["rejected"], 19);
		let (count, rows) = RejectionSample::default().read(&ledger)?;
		assert_eq!((count, rows.len(), rows[0].sequence), (20, LIMIT, 20));
		Ok(())
	}
}
