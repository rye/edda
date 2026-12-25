//! What each rolling Spansh dump added to the stored galaxy, and what it cost.
//!
//! The checkpoint of an import keeps the numbers, so they are as durable as its
//! position. docs/SPANSH-CONTRIBUTIONS.md explains the report.
use crate::{
	Artifact, Progress, eddn_status,
	gaps::{Interruption, interruptions, read_log},
	scope::Scope,
	spansh_chain::{self, Generation},
	storage::load,
};
use anyhow::Result;
use chrono::{DateTime, TimeDelta, Utc};
use edd_galaxy_store::{Contribution, Outcome, Writer};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io::ErrorKind, path::Path, time::Duration};

type Time = DateTime<Utc>;

/// Newest generations in the report.
const GENERATIONS: usize = 32;
/// Newest interruptions listed for a generation.
const INTERRUPTIONS: usize = 8;

/// Records of the dump, by what became of them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Records {
	merged: u64,
	/// The database refused their data.
	refused: u64,
	unreadable: u64,
	/// They had nothing for the store.
	ignored: u64,
	/// Nobody knows what these added. They may have been merged by an attempt that
	/// did not save its numbers.
	unmeasured: u64,
}

/// What an import has added so far.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Measurement {
	compressed_bytes: u64,
	/// Without the time that the import waited for live messages.
	pub(crate) processing: Duration,
	records: Records,
	added: Contribution,
}

impl Measurement {
	pub(crate) fn new(artifact: &Artifact, earlier: u64) -> Self {
		Self {
			compressed_bytes: artifact.bytes,
			records: Records {
				unmeasured: earlier,
				..Records::default()
			},
			..Self::default()
		}
	}

	/// Counts the records of one merge. Without a contribution it is unknown.
	pub(crate) fn add(&mut self, outcomes: &[Outcome], added: Option<Contribution>) {
		for outcome in outcomes {
			*match outcome {
				Outcome::Merged => &mut self.records.merged,
				Outcome::Refused { .. } => &mut self.records.refused,
				Outcome::Unreadable(_) => &mut self.records.unreadable,
				_ => &mut self.records.ignored,
			} += 1;
		}
		match added {
			Some(added) => self.added += added,
			None => self.records.unmeasured += outcomes.len() as u64,
		}
	}
}

pub(crate) fn is_rolling(kind: &str) -> bool {
	matches!(kind, "day" | "week" | "month")
}

/// How far a dump may have been merged, whatever its checkpoint says. The
/// database keeps this, so that a crash or a lost checkpoint cannot make records
/// that were merged before look as if they had added nothing.
pub(crate) struct Mark {
	source: String,
	/// Where earlier attempts may have come to.
	earlier: u64,
	last: u64,
}

impl Mark {
	pub(crate) async fn load(writer: &mut Writer, artifact: &Artifact) -> Result<Self> {
		// Positions that start with "spansh" are those of whole dumps.
		let source = format!("measured spansh {}", artifact.id());
		let earlier = writer.position(&source).await?;
		let earlier = earlier.map_or(Ok(0), u64::try_from)?;
		Ok(Self {
			source,
			earlier,
			last: earlier,
		})
	}

	/// Whether an earlier attempt cannot have merged the record `first` or a later
	/// one.
	pub(crate) fn is_new(&self, first: u64) -> bool {
		first > self.earlier
	}

	/// Must be called before the records up to `last` are merged.
	pub(crate) async fn advance(&mut self, writer: &mut Writer, last: u64) -> Result<()> {
		if last > self.last {
			writer
				.set_position(&self.source, i64::try_from(last)?)
				.await?;
			self.last = last;
		}
		Ok(())
	}

	/// The dump itself has a position now.
	pub(crate) async fn remove(self, writer: &mut Writer) -> Result<()> {
		sqlx::query("DELETE FROM galaxy.source_position WHERE source = $1")
			.bind(self.source)
			.execute(writer.connection())
			.await?;
		Ok(())
	}
}

/// What this root knows about the capture of live messages.
struct Capture {
	/// Every interruption between these times is known.
	since: Time,
	until: Time,
	interruptions: Vec<Interruption>,
	invalid_lines: u64,
}

impl Capture {
	/// `None` if there is no record of a durable receipt.
	fn read(root: &Path, now: Time) -> Result<Option<Self>> {
		let log = match std::fs::read(root.join("capture-events.jsonl")) {
			Ok(log) => log,
			Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
			Err(error) => return Err(error.into()),
		};
		// A listener that dies says so only when it starts again. Until then its
		// status tells how long it was alive.
		let alive = eddn_status::read_listener(&root.join("listener.json"))
			.and_then(|status| status["last_durable_at"].as_str()?.parse::<Time>().ok());
		Self::from_log(&log, alive, now)
	}

	fn from_log(log: &[u8], alive: Option<Time>, now: Time) -> Result<Option<Self>> {
		#[derive(Deserialize)]
		struct Event {
			#[serde(rename = "at")]
			_at: Time,
			#[serde(rename = "kind")]
			_kind: String,
		}
		let invalid_lines = log
			.split_inclusive(|&byte| byte == b'\n')
			// Somebody may still be writing the last one.
			.filter(|line| line.ends_with(b"\n"))
			.filter(|line| serde_json::from_slice::<Event>(line).is_err())
			.count() as u64;
		let (since, interruptions) = interruptions(read_log(log, now)?.events);
		let Some(since) = since else {
			return Ok(None);
		};
		let until = match interruptions.last() {
			Some(last) => last.until.unwrap_or(now),
			None => since,
		};
		Ok(Some(Self {
			since,
			until: until.max(alive.map_or(until, |alive| alive.min(now))),
			interruptions,
			invalid_lines,
		}))
	}
}

/// What is known about live capture between two times. No interruption is not the
/// same as no evidence.
fn capture_in(capture: Option<&Capture>, start: Time, end: Time) -> Value {
	let Some(capture) = capture.filter(|known| known.since < end && start < known.until) else {
		return json!({"evidence":"none","evidence_from":null,"evidence_until":null,
			"interruptions":null});
	};
	let is_complete = capture.since <= start && end <= capture.until && capture.invalid_lines == 0;
	let mut seconds = TimeDelta::zero();
	let overlapping: Vec<_> = capture
		.interruptions
		.iter()
		.filter(|gap| {
			let overlap = gap.until.unwrap_or(end).min(end) - gap.from.max(start);
			let overlaps = overlap > TimeDelta::zero();
			if overlaps {
				seconds += overlap;
			}
			overlaps
		})
		.collect();
	let newest = &overlapping[overlapping.len().saturating_sub(INTERRUPTIONS)..];
	json!({
		"evidence": if is_complete { "complete" } else { "partial" },
		"evidence_from": capture.since.max(start),
		"evidence_until": capture.until.min(end),
		"invalid_capture_event_lines": capture.invalid_lines,
		"interruptions": {"count":overlapping.len(), "overlap_seconds":seconds.num_seconds(),
			"newest":newest},
	})
}

/// Why the numbers of an import are not all there.
fn doubts(progress: &Progress) -> (&'static str, Vec<&'static str>) {
	let Some(measurement) = &progress.contribution else {
		return (
			"unavailable",
			vec![if progress.merged_elsewhere {
				"the tables had this dump before this root imported it"
			} else if progress.complete || progress.ordinal > 0 {
				"it was imported without measuring"
			} else {
				"no checkpoint yet"
			}],
		);
	};
	let mut doubts = Vec::new();
	if !progress.complete {
		doubts.push("the import is not complete");
	}
	if progress.merged_elsewhere {
		doubts.push("the tables had the rest before this root imported it");
	}
	if measurement.records.unmeasured > 0 {
		doubts.push("some records may have been merged without being measured");
	}
	(
		if doubts.is_empty() {
			"complete"
		} else {
			"partial"
		},
		doubts,
	)
}

fn describe(
	generation: &Generation,
	progress: Option<&Progress>,
	capture: Option<&Capture>,
) -> Value {
	let (measurement, reasons) = progress.map_or(
		("unavailable", vec!["its checkpoint cannot be read"]),
		doubts,
	);
	let numbers = progress.and_then(|progress| {
		let numbers = progress.contribution.as_ref()?;
		Some((progress, numbers))
	});
	// Until the end nobody knows what the dump has seen.
	let window = if generation.complete {
		generation.window()
	} else {
		spansh_chain::window_start(&generation.kind, generation.cutoff)
			.map(|start| (start, generation.cutoff))
	};
	json!({
		"tier": generation.kind,
		"artifact": generation.artifact,
		"etag": generation.etag,
		"source_url": generation.source_url,
		"import_complete": generation.complete,
		"measurement": measurement,
		"reasons": reasons,
		"window": window.map(|(start, end)| json!({"start":start, "end":end,
			"basis": if generation.observed_data_cutoff.is_some() { "observed" } else { "nominal" }})),
		"compressed_bytes": numbers.map(|(_, numbers)| numbers.compressed_bytes),
		"processing_seconds": numbers.map(|(_, numbers)| numbers.processing.as_secs()),
		"records": numbers.map(|(progress, numbers)| {
			let mut records = json!(numbers.records);
			records["read"] = json!(progress.ordinal);
			records
		}),
		"added": numbers.map(|(_, numbers)| numbers.added),
		"capture": window.map(|(start, end)| capture_in(capture, start, end)),
	})
}

/// The newest rolling generations of a root, the newest first. `None` if it has
/// none.
pub(crate) fn report(root: &Path, now: Time) -> Result<Option<Value>> {
	let Some(scope) = Scope::load_optional(root)? else {
		return Ok(None);
	};
	let scope = scope.intake();
	let state = spansh_chain::State::load(root, &scope)?;
	let mut generations: Vec<_> = state
		.generations
		.iter()
		.filter(|generation| is_rolling(&generation.kind))
		.collect();
	if generations.is_empty() {
		return Ok(None);
	}
	generations.sort_unstable_by_key(|generation| {
		std::cmp::Reverse((
			generation.cutoff,
			generation.kind.as_str(),
			generation.artifact.as_str(),
		))
	});
	let is_truncated = generations.len() > GENERATIONS;
	generations.truncate(GENERATIONS);
	let capture = Capture::read(root, now)?;
	let list: Vec<_> = generations
		.into_iter()
		.map(|generation| {
			let checkpoint = format!("imports/{}-{scope}.json", generation.artifact);
			let path = root.join(checkpoint);
			// The chain records a new import before its first checkpoint.
			let progress = if generation.complete {
				load::<Progress>(&path)
			} else {
				Progress::load(&path, &scope)
			}
			.ok();
			describe(generation, progress.as_ref(), capture.as_ref())
		})
		.collect();
	Ok(Some(json!({"spansh_contributions":{
		"generations":list,"generations_truncated":is_truncated}})))
}

#[cfg(test)]
mod tests;
