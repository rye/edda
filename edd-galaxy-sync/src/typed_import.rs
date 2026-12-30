//! Merges dumps and archives into the typed tables, in bounded parts. Live
//! messages go first between two parts.
use crate::{
	archives::archive_family,
	artifact_kind::ArtifactKind,
	budget, checkpoint,
	contribution::{Mark, Measurement},
	database::{Connection, worker_status},
	download::{Artifact, VerifiedArtifact},
	guard::ResourceGuard,
	import::{ArchiveImport, Progress, timed_checkpoint},
	input::{CountedInput, InterruptibleInput, decode},
	interrupt::check_import_interrupt,
	observations::Observations,
	parser,
	projection::classify,
	refusal, reporting, spansh_chain,
};
use anyhow::{Result, bail, ensure};
use edd_eddn::{outcomes::Classification, storage::atomic};
use edd_galaxy::{
	storage_limit::StorageLimit,
	write_timing::{Phase, record},
};
use edd_galaxy_model::{
	eddn::{self, Message},
	spansh,
};
use edd_galaxy_store::{Outcome, Writer};
use serde_json::Value;
use std::{
	cell::Cell,
	io::BufReader,
	path::Path,
	sync::atomic::AtomicBool,
	time::{Duration, Instant},
};
use tokio::runtime::Handle;

/// Records in one merge, which is how long a live message waits at most.
const RECORDS: usize = 1_000;
const BYTES: usize = 16 * 1024 * 1024;
/// So many waiting messages are more than the worker publishes at once.
const BEHIND: i64 = 4_000;
const POLL: Duration = Duration::from_secs(2);

pub(crate) struct Import<'a> {
	pub artifact: &'a Artifact,
	pub data: &'a VerifiedArtifact,
	/// Bytes of the largest record.
	pub bound: usize,
	pub stop: &'a AtomicBool,
	pub guard: &'a ResourceGuard,
	pub limit: &'a StorageLimit,
	/// Where the position is kept, if it is.
	pub checkpoint: Option<&'a Path>,
	pub handle: &'a Handle,
	pub writer: Writer,
	pub budget: budget::Monitor,
	pub reporting: reporting::Import,
}

/// Records that are read and not yet merged.
#[derive(Default)]
struct Part {
	/// The place of the first one in the file.
	first: u64,
	lines: Vec<Vec<u8>>,
	values: Vec<Value>,
	bytes: usize,
}

/// What an attempt knows besides its progress.
struct Work {
	/// Archive records the database refused since it last accepted one.
	refusals: u32,
	/// How many of those violated an integrity constraint.
	constraint_refusals: u32,
	/// The time until here is counted.
	since: Instant,
	/// Only for rolling dumps.
	mark: Option<Mark>,
}

impl Default for Work {
	fn default() -> Self {
		Self {
			refusals: 0,
			constraint_refusals: 0,
			since: Instant::now(),
			mark: None,
		}
	}
}

impl Work {
	fn check_archive_record(&mut self, n: u64, outcome: &Outcome) -> Result<()> {
		match outcome {
			Outcome::Merged | Outcome::Held => {
				self.refusals = 0;
				self.constraint_refusals = 0;
			}
			Outcome::Refused { sqlstate, error } => {
				self.refusals += 1;
				if sqlstate.starts_with("23") {
					self.constraint_refusals += 1;
				}
				ensure!(
					self.refusals < refusal::MAX_RUN,
					"the database refused {} records without accepting one. Last refusal, of record {n}: {error}",
					self.refusals
				);
			}
			_ => {}
		}
		Ok(())
	}

	fn spend(&mut self, progress: &mut Progress) {
		let now = Instant::now();
		if let Some(measurement) = &mut progress.contribution {
			measurement.processing += now - self.since;
		}
		self.since = now;
	}
}

impl Import<'_> {
	/// Merge what `merged` does not have yet.
	pub(crate) fn run(mut self, mut merged: Progress) -> Result<ArchiveImport> {
		let archive = self.artifact.kind == ArtifactKind::Archive;
		let (stop, bound) = (self.stop, self.bound);
		let input_bytes = Cell::new(0);
		let mut reader = self.data.reader()?;
		// Count and hash the same compressed bytes the decoder reads.
		let source = BufReader::new(CountedInput {
			reader: &mut reader,
			bytes: &input_bytes,
		});
		let input = decode(source, self.artifact.encoding);
		let mut input = BufReader::with_capacity(1 << 20, InterruptibleInput { input, stop });
		let observations = (!archive).then(|| Observations::of(self.artifact, &mut merged));
		// What is read, ahead of what is merged and what is published.
		let mut progress = merged.clone();
		let (skip, mut published) = (merged.ordinal, merged.ordinal);
		let mut cadence = checkpoint::Cadence::time_only(checkpoint::INTERVAL);
		let mut work = Work::default();
		if self.artifact.kind.is_rolling() {
			let mark = Mark::load(&mut self.writer, self.artifact);
			work.mark = Some(self.handle.block_on(mark)?);
			progress
				.contribution
				.get_or_insert_with(|| Measurement::new(self.artifact, skip));
		}
		let mut part = Part::default();
		let accept = |n: u64, value: Value, raw: &[u8]| -> Result<()> {
			if n <= progress.ordinal {
				return Ok(());
			}
			if let Some(observations) = &observations {
				observations.note(&mut progress, n, &value);
			}
			progress.ordinal = n;
			if part.lines.is_empty() {
				part.first = n;
			}
			part.bytes += raw.len();
			part.lines.push(raw.to_vec());
			part.values.push(value);
			if part.lines.len() < RECORDS && part.bytes < BYTES {
				return Ok(());
			}
			self.merge(&std::mem::take(&mut part), &mut progress, &mut work)?;
			// The next attempt has to meet an undecided run of refusals again.
			// Only the checkpoint waits. No records are buffered for the retry.
			if work.refusals == 0 {
				merged.clone_from(&progress);
			}
			cadence.completed();
			if cadence.due() {
				self.publish(&merged, input_bytes.get(), false)?;
				published = merged.ordinal;
				cadence.published();
			}
			Ok(())
		};
		let read = if archive {
			parser::raw_lines(&mut input, bound, accept)
		} else {
			parser::scan_array_from(&mut input, bound, skip, accept)
		};
		drop(input);
		let finished = read.and_then(|_| {
			self.merge(&part, &mut progress, &mut work)?;
			reader.finish(stop)?;
			// Even a short archive must remain retryable if every record hit a
			// constraint. A file of malformed inputs alone can still finish.
			ensure!(
				work.constraint_refusals == 0
					|| u64::from(work.constraint_refusals) != progress.ordinal,
				"the database refused {} records on integrity constraints, the entire archive",
				progress.ordinal
			);
			work.spend(&mut progress);
			Ok(())
		});
		if let Err(error) = finished {
			if merged.ordinal > published {
				self.publish(&merged, input_bytes.get(), true)?;
			}
			return Err(error);
		}
		if progress.implausible > 0 {
			eprintln!(
				"{} has {} records that cannot be stored, which were skipped",
				self.artifact.url, progress.implausible
			);
		}
		progress.complete = true;
		self.publish(&progress, input_bytes.get(), true)?;
		if !archive {
			self.handle
				.block_on(set_merged(&mut self.writer, self.artifact))?;
		}
		if let Some(mark) = work.mark {
			self.handle.block_on(mark.remove(&mut self.writer))?;
		}
		Ok(ArchiveImport {
			duplicates: 0,
			deferred: progress.deferred,
		})
	}

	fn merge(&mut self, part: &Part, progress: &mut Progress, work: &mut Work) -> Result<()> {
		if part.lines.is_empty() {
			return Ok(());
		}
		check_import_interrupt(self.stop)?;
		self.guard.check(self.limit)?;
		work.spend(progress);
		self.handle.block_on(async {
			self.budget.check(self.writer.connection()).await?;
			wait_for_messages(self.writer.connection(), self.stop).await
		})?;
		work.since = Instant::now();
		let archive = self.artifact.kind == ArtifactKind::Archive;
		let family = archive.then(|| archive_family(self.artifact)).transpose()?;
		let read = |line: &[u8]| {
			if archive {
				eddn::read(line)
			} else {
				Ok(Message::Systems(vec![spansh::read(line)?]))
			}
		};
		let is_new = work
			.mark
			.as_ref()
			.is_some_and(|mark| mark.is_new(part.first));
		if let Some(mark) = &mut work.mark {
			let advance = mark.advance(&mut self.writer, progress.ordinal);
			self.handle.block_on(advance)?;
		}
		let start = Instant::now();
		let merged = self.handle.block_on(async {
			if is_new {
				let (written, outcomes, added) =
					self.writer.each_measured(&part.lines, read).await?;
				return Ok((written, outcomes, Some(added)));
			}
			let (written, outcomes) = self.writer.each(&part.lines, read).await?;
			anyhow::Ok((written, outcomes, None))
		});
		record(Phase::Apply, start, &merged, |(written, ..)| {
			written.reports
		});
		let (_, outcomes, added) = merged?;
		if !archive {
			check_dump_records(&outcomes)?;
		}
		for ((n, value), outcome) in (part.first..).zip(&part.values).zip(&outcomes) {
			if archive {
				work.check_archive_record(n, outcome)?;
			}
			let (classification, reason) = classify(outcome);
			match classification {
				Classification::UnsupportedSchema | Classification::UnsupportedEvent => {
					if family
						.as_deref()
						.is_some_and(|family| !is_for(family, value))
					{
						progress.foreign += 1;
						continue;
					}
					// Counting it would complete the file without its data.
					bail!(
						"archive import stopped: the typed tables have no place for a message of {}",
						value["$schemaRef"]
					);
				}
				Classification::Deferred => progress.deferred += 1,
				Classification::Rejected => {
					if archive {
						eprintln!("skipped record {n}: {}", reason.unwrap_or_default());
					}
					progress.implausible += 1;
				}
				Classification::Applied => {
					progress.selected += 1;
					if archive {
						self.reporting.archive(value);
					}
				}
				_ => progress.selected += 1,
			}
		}
		if !archive {
			self.reporting.spansh(&part.values);
		}
		if let Some(measurement) = &mut progress.contribution {
			measurement.add(&outcomes, added);
		}
		work.spend(progress);
		Ok(())
	}

	/// The merges before this are durable, each with its own commit.
	fn publish(&mut self, progress: &Progress, position: u64, stopping: bool) -> Result<()> {
		if let Some(path) = self.checkpoint {
			timed_checkpoint(|| atomic(path, progress))?;
		}
		self.handle
			.block_on(self.reporting.publish(progress, Some(position), stopping));
		Ok(())
	}
}

/// Stops the import of a dump when no record of a full part could be stored. The dump then
/// stays to be imported again, instead of counting as done without its systems.
fn check_dump_records(outcomes: &[Outcome]) -> Result<()> {
	let is_unreadable = |outcome: &Outcome| matches!(outcome, Outcome::Unreadable(_));
	let is_lost =
		|outcome: &Outcome| matches!(outcome, Outcome::Refused { .. }) || is_unreadable(outcome);
	if outcomes.len() < RECORDS || !outcomes.iter().all(is_lost) {
		return Ok(());
	}
	if let Some(Outcome::Unreadable(error)) = outcomes.iter().find(|one| is_unreadable(one)) {
		bail!(
			"none of {} records in a row could be stored, so the format of the dump has probably \
			changed: {error}",
			outcomes.len()
		);
	}
	bail!(
		"the database refused {} records in a row, so the fault is probably not in the records",
		outcomes.len()
	);
}

/// Whether a message is one of those that an archive family is for. The archive
/// files a message by its event, so a `journal/1` message with an event that has
/// a schema of its own, such as `CodexEntry`, is in that schema's file.
fn is_for(family: &str, message: &Value) -> bool {
	let schema = edd_galaxy::eddn_short_schema(message["$schemaRef"].as_str().unwrap_or(""));
	let event = message["message"]["event"].as_str();
	edd_galaxy::archive_messages(family).any(|(expected, expected_event)| {
		expected == schema && (expected_event.is_none() || expected_event == event)
	})
}

/// Whether the tables have a dump already, from any program. A dump that was
/// left out on purpose counts too.
pub(crate) async fn is_merged(writer: &mut Writer, artifact: &Artifact) -> Result<bool> {
	let source = spansh_chain::source(&artifact.id());
	Ok(writer.position(&source).await?.is_some())
}

/// Remembers in the tables that they have a dump.
pub(crate) async fn set_merged(writer: &mut Writer, artifact: &Artifact) -> Result<()> {
	if !is_merged(writer, artifact).await? {
		let source = spansh_chain::source(&artifact.id());
		writer.set_position(&source, 1).await?;
	}
	Ok(())
}

/// Waits while a running worker has more messages than it merges at once. The
/// spool deletes messages after some time, but a dump stays. A worker that does
/// not report does not hold anything up.
async fn wait_for_messages(db: &mut Connection, stop: &AtomicBool) -> Result<()> {
	if !worker_status::exists(db).await? {
		return Ok(());
	}
	let mut told = false;
	loop {
		let behind = worker_status::messages_behind(db).await?;
		let Some(behind) = behind.filter(|&behind| behind >= BEHIND) else {
			return Ok(());
		};
		if !told {
			eprintln!("The import waits for {behind} live messages to be merged first");
			told = true;
		}
		check_import_interrupt(stop)?;
		tokio::time::sleep(POLL).await;
	}
}

#[cfg(test)]
mod tests {
	use super::{RECORDS, check_dump_records, is_for};
	use edd_galaxy_store::Outcome;
	use serde_json::json;

	#[test]
	fn a_dump_that_loses_every_record_of_a_part_is_not_done() {
		let unreadable = || Outcome::Unreadable("invalid type: map".into());
		let refused = || Outcome::Refused {
			sqlstate: "54000".into(),
			error: "too large".into(),
		};
		let part = |lost: fn() -> Outcome, count: usize| -> Vec<_> {
			std::iter::repeat_with(lost).take(count).collect()
		};
		let mut mixed = part(refused, RECORDS - 1);
		mixed.push(unreadable());
		let error = check_dump_records(&mixed).unwrap_err().to_string();
		assert!(
			error.contains("format") && error.contains("invalid type: map"),
			"{error}"
		);
		let error = check_dump_records(&part(refused, RECORDS)).unwrap_err();
		assert!(error.to_string().contains("refused"), "{error}");

		mixed.push(Outcome::Merged);
		check_dump_records(&mixed).unwrap();
		check_dump_records(&part(unreadable, RECORDS - 1)).unwrap();
	}

	fn message(schema: &str, event: Option<&str>) -> serde_json::Value {
		json!({"$schemaRef": format!("https://eddn.edcd.io/schemas/{schema}"),
			"header": {}, "message": {"event": event}})
	}

	#[test]
	fn a_journal_message_with_an_event_of_another_schema_is_not_for_its_file() {
		let codex = "Journal.CodexEntry";
		assert!(is_for(codex, &message("codexentry/1", Some("CodexEntry"))));
		assert!(!is_for(codex, &message("journal/1", Some("CodexEntry"))));
		assert!(is_for(
			"Journal.FSDJump",
			&message("journal/1", Some("FSDJump"))
		));
		assert!(!is_for(
			"Journal.FSDJump",
			&message("journal/1", Some("Scan"))
		));
		assert!(is_for("Commodity", &message("commodity/3", None)));
		assert!(!is_for("Commodity", &message("commodity/2", None)));
		assert!(is_for("Outfitting", &message("outfitting/2", None)));
		assert!(!is_for("Outfitting", &message("outfitting/3", None)));
		assert!(is_for("Outfitting3", &message("outfitting/3", None)));
		assert!(!is_for("Outfitting3", &message("outfitting/2", None)));
		assert!(!is_for(
			"Journal.Unknown",
			&message("journal/1", Some("Unknown"))
		));
	}
}
