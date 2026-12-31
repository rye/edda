//! The outcome totals and spool usage a worker publishes with its status.
use crate::patience::Queue;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use edd_eddn::{
	outcomes::{Classification, Ledger, RejectionSample},
	retention,
	spool::Reader,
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
	rejections: RejectionSample,
	warned: bool,
	warned_rejections: bool,
}

impl Outcomes {
	/// `quota` is the configured capture quota, if this worker knows it.
	pub(crate) fn new(root: &Path, quota: Option<u64>) -> Self {
		Self {
			root: root.to_owned(),
			quota,
			ledger: None,
			rejections: RejectionSample::default(),
			warned: false,
			warned_rejections: false,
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
					eprintln!(
						"warning: the dashboard does not get the numbers of merged and rejected EDDN messages, because they cannot be read: {error:#}"
					);
				}
				None
			}
		};
		(queue.latest().unwrap_or(ack), totals)
	}

	/// Reads counters, bounded held metadata and file sizes, never message payloads.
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
					"schema":kind.schema,"event":kind.event,"classification":kind.classification.as_str(),
					"reason":kind.reason,"messages":kind.messages,"held":kind.held,
					"last_sequence":kind.last_sequence,"last_at":time(kind.last_at)
				})
			})
			.collect();
		// An unavailable diagnostic must not hide the ordinary outcome totals.
		let diagnostics = self.rejections.read(ledger);
		if diagnostics.is_err() && !self.warned_rejections {
			eprintln!(
				"warning: the dashboard does not get the details of rejected EDDN messages, because they cannot be read from outcomes.sqlite"
			);
		}
		self.warned_rejections = diagnostics.is_err();
		let rejections = diagnostics.ok().map(|(held, sample)| {
			let rows: Vec<_> = sample
				.into_iter()
				.map(|row| {
					json!({
						"sequence":row.sequence.to_string(), "recorded_at":time(row.recorded_at),
						"schema":row.schema, "event":row.event, "reason":row.reason,
					})
				})
				.collect();
			json!({"held":held, "sample":rows})
		});
		let usage = queue.read(Reader::usage)?;
		let untracked = usage
			.oldest
			.map_or(Ok(0), |oldest| ledger.unrecorded(oldest.sequence..=ack))?;
		Ok(json!({
			"version":1,"tracked_from":totals.tracked_from,"untracked":untracked,
			"held":totals.held,"held_bytes":totals.held_bytes,"counts":counts,"kinds":kinds,"rejections":rejections,
			"spool":{
				"bytes":usage.bytes,
				"quota_bytes":self.quota.map(|quota| retention::effective_quota(&self.root, quota).0),
				"file_bytes":usage.file_bytes,
				"oldest_sequence":usage.oldest.map(|oldest| oldest.sequence),
				"oldest_at":usage.oldest.and_then(|oldest| time(oldest.captured_at))
			}
		}))
	}
}

fn time(seconds: i64) -> Option<DateTime<Utc>> {
	DateTime::from_timestamp(seconds, 0)
}

#[test]
fn status_explains_pre_category_rejections_without_copying_errors() -> Result<()> {
	use edd_eddn::{
		Connections,
		outcomes::{Entry, FILE},
	};
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	crate::init(root)?;
	let queue = Queue::new(&Connections::new(root), edd_eddn::retry::Gate::default());
	let mut ledger = Ledger::open(root)?;
	let payload = json!({
		"$schemaRef": "https://eddn.edcd.io/schemas/approachsettlement/1",
		"header": {"gameversion": "4.0"},
		"message": {
			"event": "ApproachSettlement", "timestamp": "2026-01-01T00:00:00Z",
			"StarSystem": "Sol", "SystemAddress": 10_477_373_803_u64, "StarPos": [10000, 0, 0]
		}
	});
	let error = edd_galaxy_model::eddn::read(&serde_json::to_vec(&payload)?)
		.err()
		.context("expected the reader to reject the conflicting position")?;
	let known = format!("{error:#}");
	let known = known.as_str();
	let rejected = |sequence, reason: &str| Entry {
		sequence,
		schema: Some("approachsettlement/1".into()),
		event: Some("ApproachSettlement".into()),
		classification: Classification::Rejected,
		reason: Some(reason.into()),
		bytes: 1,
		captured_at: 42,
		checksum: [0; 32],
	};
	ledger.commit(&[rejected(1, known)])?;
	// Before classification, the kind lacked a reason but the held row had it.
	rusqlite::Connection::open(root.join(FILE))?.execute("UPDATE kind SET reason = ''", [])?;
	let mut worker = Outcomes::new(root, None);
	let first = worker.totals(&queue, 1)?;
	assert!(first["kinds"][0]["reason"].is_null());
	assert_eq!(
		first["rejections"]["sample"][0]["reason"],
		"position_address_mismatch"
	);
	assert!(!first.to_string().contains(known));

	ledger.commit(&[
		rejected(2, &format!("{known} private detail")),
		rejected(3, "approachsettlement/1: the message has no time"),
		rejected(4, r#"approachsettlement/1: invalid time "private detail""#),
	])?;
	let next = worker.totals(&queue, 4)?;
	assert_eq!(next["rejections"]["held"], 4);
	let rows = &next["rejections"]["sample"];
	assert_eq!(rows[0]["reason"], "invalid_time");
	assert_eq!(rows[1]["reason"], "missing_time");
	assert_eq!(rows[2]["sequence"], "2");
	assert!(rows[2]["reason"].is_null());
	assert_eq!(rows[3]["event"], "ApproachSettlement");
	assert!(rows[3]["recorded_at"].is_string());
	assert!(!next.to_string().contains("private detail"));
	assert_eq!(ledger.held(1..=1, 1)?[0].reason.as_deref(), Some(known));
	Ok(())
}
