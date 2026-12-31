//! Bounded, local-only diagnostics over copied source journals. No transport,
//! SQL connection, archive writes, receipt claims or checkpoint changes.
use anyhow::{Context, Result, ensure};
use clap::Parser;
use edd_commander_state::{
	Checkpoint, CheckpointBounds, Disposition, MATERIAL_NEUTRAL_PARSER_VERSION, MaterialCategory,
	MaterialEventKind, Materials, ReconciliationStatus,
};
use edd_journal_archive::StoredRecord;
use edd_journal_protocol::{JournalRecord, MAX_RECORD_BYTES};
use serde_json::{Value, json};
use std::{
	collections::BTreeMap,
	fs::{self, File},
	io::{BufRead, BufReader, Read},
	path::PathBuf,
};

#[derive(Parser)]
#[command(
	about = "Check how Eddington counts engineering materials: compare its numbers with the lists that the game writes into the journal. Changes nothing, and needs no server"
)]
struct Args {
	/// Folder with copies of the journal files, Journal.*.log.
	#[arg(long)]
	journal_dir: PathBuf,
	/// Give up if the files have more lines than this.
	#[arg(long, default_value_t = 100_000, value_parser = clap::value_parser!(u64).range(1..=5_000_000))]
	max_records: u64,
	/// Give up if the files have more bytes than this.
	#[arg(long, default_value_t = 64*1024*1024, value_parser = clap::value_parser!(u64).range(1..=1_099_511_627_776))]
	max_source_bytes: u64,
	/// How many differences to show in detail, from 0 to 100.
	#[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(0..=100))]
	max_samples: u32,
}
fn journal_files(directory: &std::path::Path) -> Result<Vec<PathBuf>> {
	let mut files = Vec::new();
	for entry in fs::read_dir(directory)? {
		let entry = entry?;
		if entry
			.file_name()
			.to_str()
			.is_some_and(|name| name.starts_with("Journal.") && name.strip_suffix(".log").is_some())
		{
			ensure!(
				entry.file_type()?.is_file(),
				"something named like a journal file is not a regular file"
			);
			files.push(entry.path());
			ensure!(
				files.len() <= 4096,
				"the folder has more than 4,096 journal files"
			);
		}
	}
	files.sort();
	ensure!(!files.is_empty(), "no Journal.*.log files found");
	Ok(files)
}

#[derive(Default)]
struct MaterialAudit {
	summary: BTreeMap<&'static str, u64>,
	samples: Vec<Value>,
	latest_session_start: Option<u64>,
	previous_snapshots: BTreeMap<MaterialCategory, (u64, usize)>,
	interval_events: BTreeMap<MaterialCategory, BTreeMap<MaterialEventKind, u64>>,
	boundary_summary: BTreeMap<&'static str, BTreeMap<&'static str, u64>>,
}

impl MaterialAudit {
	fn before_record(
		&mut self,
		materials: &Materials,
		value: &Value,
		sequence: u64,
		file_index: usize,
		max_samples: usize,
	) {
		if value.get("event").and_then(Value::as_str) == Some("Commander") {
			self.latest_session_start = Some(sequence);
		}
		for result in materials.reconcile(value) {
			let label = match result.status {
				ReconciliationStatus::Match => "matched",
				ReconciliationStatus::Mismatch => "mismatched",
				ReconciliationStatus::Unverifiable => "unverifiable",
				ReconciliationStatus::InvalidSnapshot => "invalid_snapshot",
			};
			*self.summary.entry(label).or_default() += 1;
			let previous = self.previous_snapshots.get(&result.category).copied();
			let session_started = previous
				.map(|(prior, _)| self.latest_session_start.is_some_and(|start| start > prior));
			let boundary = match session_started {
				None => "no_prior_snapshot",
				Some(true) => "session_start_since_prior_snapshot",
				Some(false) => "no_session_start_since_prior_snapshot",
			};
			*self
				.boundary_summary
				.entry(boundary)
				.or_default()
				.entry(label)
				.or_default() += 1;
			if result.status == ReconciliationStatus::Mismatch && self.samples.len() < max_samples {
				self.samples.push(json!({"sequence":sequence,"category":result.category,
				"different_materials":result.differences.len(),
				"differences":result.differences.iter().take(20).collect::<Vec<_>>(),
				"interval": {
					"previous_snapshot_sequence":previous.map(|(prior,_)|prior),
					"latest_session_start_sequence":self.latest_session_start,
					"session_start_since_prior_snapshot":session_started,
					"file_changed_since_prior_snapshot":previous.map(|(_,file)|file != file_index),
					"material_event_counts":self.interval_events.get(&result.category).cloned().unwrap_or_default(),
					"last_inventory_event":materials.evidence(result.category)
						.map(|evidence|json!({
							"sequence":evidence.sequence,
							"event_kind":evidence.event_kind
						}))
				}}));
			}
			self.previous_snapshots
				.insert(result.category, (sequence, file_index));
			self.interval_events.remove(&result.category);
		}
	}

	fn after_record(&mut self, materials: &Materials, sequence: u64) {
		// Evidence identifies interpreted category transactions. Count only
		// this record, once per affected category, excluding snapshots.
		// The event kinds are an enum, so this stays finite even when source
		// event names are arbitrary or malformed.
		for category in MaterialCategory::ALL {
			if let Some(event) = materials.evidence(category)
				&& event.sequence == sequence
				&& event.event_kind != MaterialEventKind::Materials
			{
				*self
					.interval_events
					.entry(category)
					.or_default()
					.entry(event.event_kind)
					.or_default() += 1;
			}
		}
	}
	fn report(
		&self,
		files: usize,
		source_bytes: u64,
		partial_tail_bytes: u64,
		checkpoint: &Checkpoint,
		dispositions: &BTreeMap<Disposition, u64>,
	) -> Result<()> {
		let progress = checkpoint.progress();
		let mismatched = self.summary.get("mismatched").copied().unwrap_or(0);
		println!(
			"{}",
			serde_json::to_string_pretty(&json!({
				"schema_version":2,"parser_version":MATERIAL_NEUTRAL_PARSER_VERSION,"status":"completed",
				"files":files,"source_bytes":source_bytes,"complete_records":checkpoint.processed_through(),
				"partial_tail_bytes":partial_tail_bytes,"snapshot_categories":self.summary,
				"snapshot_categories_by_session_boundary":self.boundary_summary,
				"mismatch_samples":self.samples,"mismatch_samples_omitted":mismatched.saturating_sub(self.samples.len() as u64),
				"disposition_counts":dispositions,"unknown_events":progress.unknown_events(),
				"malformed_events":progress.malformed_events(),"warnings":progress.warnings(),
				"final_category_complete":checkpoint.materials().completeness(),
				"scope":"Local copied history only. Differences may reflect missing sessions or game activity outside the supplied files; matches are not live server confirmation."
			}))?
		);
		Ok(())
	}
}

/// Runs the command `eddington journal-audit`, and prints a report as JSON.
///
/// The game sometimes writes a complete list of the engineering materials into the
/// journal. Between two lists, Eddington computes the numbers from what happens. This
/// command compares its result with each list, to find mistakes in the rules. It works
/// with a folder of journal files, needs no server, and changes nothing. Differences are
/// in the report, and are not an error.
///
/// `input` begins with the name of the program. For `--help` or a wrong command line, the
/// function prints the text and ends the process.
///
/// # Errors
///
/// Returns an error if the folder has no journal files, if a file cannot be read, or if
/// the files exceed one of the limits on the command line.
pub fn run_audit(input: Vec<std::ffi::OsString>) -> Result<()> {
	let args = Args::parse_from(input);
	let files = journal_files(&args.journal_dir)?;
	let mut checkpoint = Checkpoint::new(MATERIAL_NEUTRAL_PARSER_VERSION);
	let bounds = CheckpointBounds {
		max_bytes: 1_048_576,
		max_material_items_per_category: 1024,
		max_material_name_bytes: 256,
		max_exploration_systems: 1,
		max_exploration_bodies_per_system: 1,
		max_warning_codes: 64,
	};
	let mut source_bytes = 0u64;
	let mut partial_tail_bytes = 0u64;
	let mut audit = MaterialAudit::default();
	let mut dispositions = BTreeMap::<Disposition, u64>::new();
	for (file_index, path) in files.iter().enumerate() {
		let mut input = BufReader::new(File::open(path)?);
		let mut offset = 0u64;
		let mut raw = Vec::new();
		loop {
			raw.clear();
			let size = (&mut input)
				.take((MAX_RECORD_BYTES + 1) as u64)
				.read_until(b'\n', &mut raw)?;
			if size == 0 {
				break;
			}
			source_bytes = source_bytes
				.checked_add(size as u64)
				.ok_or_else(|| anyhow::anyhow!("source byte counter overflow"))?;
			ensure!(
				source_bytes <= args.max_source_bytes,
				"the journal files have more than {} bytes, the limit of --max-source-bytes",
				args.max_source_bytes
			);
			ensure!(
				size <= MAX_RECORD_BYTES,
				"a line of the journal has more than {MAX_RECORD_BYTES} bytes"
			);
			if !raw.ends_with(b"\n") {
				partial_tail_bytes += size as u64;
				break;
			}
			ensure!(
				checkpoint.processed_through() < args.max_records,
				"the journal files have more than {} lines, the limit of --max-records",
				args.max_records
			);
			let sequence = checkpoint.processed_through() + 1;
			let parsed = serde_json::from_slice::<Value>(&raw).ok();
			if let Some(value) = &parsed {
				audit.before_record(
					checkpoint.materials(),
					value,
					sequence,
					file_index,
					args.max_samples as usize,
				);
			}
			// The pure reducer only consumes parsed values, source sequence and
			// receipt metadata. This local audit has no receipt observation.
			let stored = StoredRecord {
				record: JournalRecord {
					sequence,
					file_id: "local-audit".into(),
					byte_offset: offset,
					event_id: String::new(),
					raw_line: String::new(),
				},
				received_at_unix: 0,
			};
			let disposition = checkpoint.advance(parsed.as_ref(), &stored);
			*dispositions.entry(disposition).or_default() += 1;
			audit.after_record(checkpoint.materials(), sequence);
			// This audit needs materials only. Drop unrelated dossiers and
			// enforce the existing checkpoint envelope after every record.
			checkpoint.keep_only_materials();
			checkpoint
				.encode(&bounds)
				.context("materials exceed audit bounds")?;
			offset += size as u64;
		}
	}
	audit.report(
		files.len(),
		source_bytes,
		partial_tail_bytes,
		&checkpoint,
		&dispositions,
	)
}
