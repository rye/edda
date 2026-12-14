//! The outcome totals and spool usage a worker publishes with its status.
use crate::{patience::Queue, spool::Reader};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use edda_eddn::{
	outcomes::{Classification, Ledger},
	retention,
};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// Kinds published, those with the most held messages first. Their names are
/// bounded by the ledger, which keeps the value below the column's limit.
const KINDS: usize = 64;

pub(crate) struct Outcomes {
	root: PathBuf,
	quota: Option<u64>,
	ledger: Option<Ledger>,
	warned: bool,
}

impl Outcomes {
	/// `quota` is the configured capture quota, if this worker knows it.
	pub(crate) fn new(root: &Path, quota: Option<u64>) -> Self {
		Self {
			root: root.to_owned(),
			quota,
			ledger: None,
			warned: false,
		}
	}

	/// The newest captured sequence and the totals. Totals that cannot be read
	/// are absent, because the status must not stop projection.
	pub(crate) fn sample(&mut self, queue: &Queue, ack: u64) -> (u64, Option<Value>) {
		let totals = match self.totals(queue, ack) {
			Ok(totals) => {
				self.warned = false;
				Some(totals)
			}
			Err(error) => {
				self.ledger = None;
				if !self.warned {
					self.warned = true;
					eprintln!("warning: EDDN outcome totals are unavailable: {error:#}");
				}
				None
			}
		};
		(queue.latest().unwrap_or(ack), totals)
	}

	/// Reads counters, range ends and file sizes only, never messages.
	fn totals(&mut self, queue: &Queue, ack: u64) -> Result<Value> {
		if self.ledger.is_none() {
			self.ledger = Ledger::open_existing(&self.root)?;
		}
		let ledger = self.ledger.as_ref().context("no outcome ledger")?;
		let totals = ledger.totals()?;
		let counts: Map<_, _> = Classification::ALL
			.into_iter()
			.map(|value| {
				let name = value.as_str();
				let count = totals.counts.get(name).copied().unwrap_or(0);
				(name.to_owned(), json!(count))
			})
			.collect();
		let kinds: Vec<_> = ledger
			.kinds(KINDS)?
			.into_iter()
			.map(|kind| {
				json!({
					"schema":kind.schema,"event":kind.event,"classification":kind.classification,
					"reason":kind.reason,"messages":kind.messages,"held":kind.held,
					"last_sequence":kind.last_sequence,"last_at":time(kind.last_at)
				})
			})
			.collect();
		let usage = queue.read(Reader::usage)?;
		let untracked = usage
			.oldest
			.map_or(Ok(0), |(oldest, _)| ledger.unrecorded(oldest, ack))?;
		Ok(json!({
			"version":1,"tracked_from":totals.tracked_from,"untracked":untracked,
			"held":totals.held,"held_bytes":totals.held_bytes,"counts":counts,"kinds":kinds,
			"spool":{
				"bytes":usage.bytes,
				"quota_bytes":self.quota.map(|quota| retention::effective_quota(&self.root, quota).0),
				"file_bytes":usage.file_bytes,
				"oldest_sequence":usage.oldest.map(|oldest| oldest.0),
				"oldest_at":usage.oldest.and_then(|oldest| time(oldest.1))
			}
		}))
	}
}

fn time(seconds: i64) -> Option<DateTime<Utc>> {
	DateTime::from_timestamp(seconds, 0)
}
