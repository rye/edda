//! Outcomes for messages acknowledged before the outcome ledger existed.
//!
//! The ACK proves that a worker processed these messages, but not how. Their
//! outcome is derived from the spool alone, assuming that worker supported the
//! same schemas and events as this build. Where the outcome depended on the
//! database at that time, the message is held instead of assumed handled.
use crate::scope::{self, Decision, Scope};
use anyhow::{Context, Result, ensure};
use edda_eddn::{
	outcomes::{Classification, Entry, Ledger},
	spool::{Message, Reader},
	storage,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, time::Duration};

const PAGE_MESSAGES: usize = 2_048;
const PAGE_BYTES: usize = 8 * 1024 * 1024;
/// Pause after each ledger commit. SQLite retries a waiting writer at least
/// every 100 ms, so a worker always gets its turn at the ledger.
const PAUSE: Duration = Duration::from_millis(120);

/// Outcomes and deleted ranges for the next ledger transaction. Several short
/// pages share one, because each transaction syncs storage.
#[derive(Default)]
struct Batch {
	entries: Vec<Entry>,
	deleted: Vec<(u64, u64)>,
}

impl Batch {
	fn full(&self) -> bool {
		self.entries.len() + self.deleted.len() >= PAGE_MESSAGES
	}
	fn record(&mut self, ledger: &mut Ledger) -> Result<()> {
		ledger.commit_missing(&self.entries, &self.deleted)?;
		self.entries.clear();
		self.deleted.clear();
		Ok(())
	}
}

/// The outcome of one acknowledged message, and why it is uncertain if it is.
fn classify(
	scope: &Scope,
	envelope: Option<&Value>,
	quarantined: bool,
) -> (Classification, Option<&'static str>) {
	if quarantined {
		return (Classification::Rejected, Some("quarantined"));
	}
	let Some(envelope) = envelope else {
		return (Classification::Rejected, Some("invalid_json"));
	};
	if let Some(classification) = scope::not_projected(envelope) {
		return (classification, None);
	}
	match scope::eddn_own_decision(scope, envelope) {
		// The worker acknowledged a located message only after its ingestion
		// committed, or after quarantining it.
		Some(Decision::Selected) => (
			Classification::Applied,
			Some("acknowledged_before_tracking"),
		),
		Some(Decision::Outside) => (Classification::OutsideScope, None),
		Some(Decision::Deferred) => (Classification::Deferred, None),
		None => (Classification::Deferred, Some("outcome_unknown")),
	}
}

fn entry(scope: &Scope, message: &Message, quarantined: bool) -> Entry {
	let envelope = serde_json::from_slice::<Value>(&message.payload).ok();
	let (classification, reason) = classify(scope, envelope.as_ref(), quarantined);
	let text = |value: &Value| value.as_str().map(str::to_owned);
	Entry {
		sequence: message.sequence,
		schema: envelope
			.as_ref()
			.and_then(|v| v["$schemaRef"].as_str())
			.map(|schema| edda_galaxy::eddn_short_schema(schema).to_owned()),
		event: envelope.as_ref().and_then(|v| text(&v["message"]["event"])),
		classification,
		reason: reason.map(str::to_owned),
		bytes: message.payload.len() as u64,
		captured_at: message.captured_at,
		checksum: message.checksum,
	}
}

/// Record the outcome of every acknowledged message without one, in order.
/// Pages are read and recorded in short transactions with pauses between them,
/// so capture and a worker keep running. An interrupted run continues where it
/// stopped.
pub fn run(root: &Path, from: Option<u64>, through: Option<u64>, apply: bool) -> Result<Value> {
	let scope = Scope::load(root).context("configure-scope required before classification")?;
	let queue = Reader::open(root)?;
	ensure!(
		matches!(queue, Reader::Sqlite(_)),
		"classification requires a SQLite queue; run scripts/galaxy-queue-migrate.py"
	);
	let mut ledger = if apply {
		Ledger::open(root)?
	} else {
		Ledger::open_existing(root)?.map_or_else(Ledger::empty, Ok)?
	};
	let ack = storage::ack(root)?;
	ledger.check_queue(&queue, ack)?;
	let through = through.unwrap_or(u64::MAX).min(ack);
	let mut from = from
		.unwrap_or(1)
		.max(queue.oldest()?.map_or(1, |(sequence, _)| sequence));
	let mut totals = BTreeMap::<(&str, Option<String>), (u64, u64)>::new();
	let (mut messages, mut held, mut held_bytes, mut deleted) = (0, 0, 0, 0);
	let mut batch = Batch::default();
	while let Some((first, last)) = ledger.next_gap(from, through)? {
		if apply && batch.full() {
			batch.record(&mut ledger)?;
			std::thread::sleep(PAUSE);
		}
		let page = queue.page(first, last, PAGE_MESSAGES, PAGE_BYTES)?;
		let Some(end) = page.last().map(|message| message.sequence) else {
			deleted += last + 1 - first;
			batch.deleted.push((first, last));
			from = last + 1;
			continue;
		};
		let quarantined = queue.quarantined(first, end)?;
		let entries: Vec<_> = page
			.iter()
			.map(|message| entry(&scope, message, quarantined.contains(&message.sequence)))
			.collect();
		for entry in &entries {
			let total = totals
				.entry((entry.classification.as_str(), entry.reason.clone()))
				.or_default();
			total.0 += 1;
			total.1 += entry.bytes;
			messages += 1;
			if entry.classification.held() {
				held += 1;
				held_bytes += entry.bytes;
			}
		}
		// Acknowledged messages never return, so a hole between two retained
		// ones was deleted earlier. Left unrecorded, it would look untracked.
		let mut expected = first;
		for message in &page {
			if message.sequence > expected {
				deleted += message.sequence - expected;
				batch.deleted.push((expected, message.sequence - 1));
			}
			expected = message.sequence + 1;
		}
		if apply {
			batch.entries.extend(entries);
		} else {
			batch.deleted.clear();
		}
		from = end + 1;
	}
	if apply {
		batch.record(&mut ledger)?;
	}
	let outcomes: Vec<_> = totals
		.into_iter()
		.map(|((classification, reason), (messages, bytes))| {
			json!({"classification":classification,"reason":reason,"messages":messages,"bytes":bytes})
		})
		.collect();
	Ok(
		json!({"applied":apply,"through":through,"messages":messages,"already_deleted":deleted,"held":held,"held_bytes":held_bytes,"outcomes":outcomes}),
	)
}

#[cfg(test)]
mod tests;
