//! Bounded, local-only diagnostics over copied source journals. No transport,
//! SQL connection, archive writes, receipt claims or checkpoint changes.
use anyhow::{Result, ensure};
use clap::Parser;
use edd_commander::{
	CheckpointBounds, MATERIAL_NEUTRAL_PARSER_VERSION, Projection, ReconciliationStatus,
	StoredRecord, encode_checkpoint,
};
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
	about = "Compare calculated engineering materials with later snapshots in copied journals; read-only, no SQL or network"
)]
struct Args {
	#[arg(long)]
	journal_dir: PathBuf,
	#[arg(long, default_value_t=100_000, value_parser=clap::value_parser!(u64).range(1..=5_000_000))]
	max_records: u64,
	#[arg(long, default_value_t=64*1024*1024, value_parser=clap::value_parser!(u64).range(1..=1_099_511_627_776))]
	max_source_bytes: u64,
	#[arg(long, default_value_t=20, value_parser=clap::value_parser!(u32).range(0..=100))]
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
				"journal input must be a regular file"
			);
			files.push(entry.path());
			ensure!(
				files.len() <= 4096,
				"journal file count exceeds audit bound"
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
	previous_snapshots: BTreeMap<&'static str, (u64, usize)>,
	interval_events: BTreeMap<&'static str, BTreeMap<String, u64>>,
	boundary_summary: BTreeMap<&'static str, BTreeMap<&'static str, u64>>,
}

impl MaterialAudit {
	fn before_record(
		&mut self,
		projection: &Projection,
		value: &Value,
		sequence: u64,
		file_index: usize,
		max_samples: usize,
	) {
		if value.get("event").and_then(Value::as_str) == Some("Commander") {
			self.latest_session_start = Some(sequence);
		}
		for result in projection.reconcile_materials(value) {
			let label = match result.status {
				ReconciliationStatus::Match => "matched",
				ReconciliationStatus::Mismatch => "mismatched",
				ReconciliationStatus::Unverifiable => "unverifiable",
				ReconciliationStatus::InvalidSnapshot => "invalid_snapshot",
			};
			*self.summary.entry(label).or_default() += 1;
			let previous = self.previous_snapshots.get(result.category).copied();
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
					"material_event_counts":self.interval_events.get(result.category).cloned().unwrap_or_default(),
					"last_inventory_event":projection.inventory_evidence.as_ref()
						.and_then(|evidence|evidence.categories.get(result.category))
						.map(|evidence|json!({"sequence":evidence.sequence,"event_kind":evidence.event_kind}))
				}}));
			}
			self.previous_snapshots
				.insert(result.category, (sequence, file_index));
			self.interval_events.remove(result.category);
		}
	}

	fn after_record(&mut self, projection: &Projection, sequence: u64) -> Result<()> {
		// Evidence identifies interpreted category transactions. Count only
		// this record, once per affected category, excluding snapshots.
		// Enum-derived keys keep this diagnostic state finite even when
		// source event names are arbitrary or malformed.
		if let Some(evidence) = &projection.inventory_evidence {
			for category in ["Raw", "Manufactured", "Encoded"] {
				if let Some(event) = evidence.categories.get(category)
					&& event.sequence == sequence
				{
					let kind = serde_json::to_value(event.event_kind)?;
					let kind = kind
						.as_str()
						.expect("inventory event kind is an enum string");
					if kind != "Materials" {
						*self
							.interval_events
							.entry(category)
							.or_default()
							.entry(kind.to_owned())
							.or_default() += 1;
					}
				}
			}
		}
		Ok(())
	}
	fn report(
		&self,
		files: usize,
		source_bytes: u64,
		partial_tail_bytes: u64,
		projection: &Projection,
		dispositions: &BTreeMap<&str, u64>,
	) -> Result<()> {
		let mismatched = self.summary.get("mismatched").copied().unwrap_or(0);
		println!(
			"{}",
			serde_json::to_string_pretty(&json!({
				"schema_version":2,"parser_version":MATERIAL_NEUTRAL_PARSER_VERSION,"status":"completed",
				"files":files,"source_bytes":source_bytes,"complete_records":projection.processed_through,
				"partial_tail_bytes":partial_tail_bytes,"snapshot_categories":self.summary,
				"snapshot_categories_by_session_boundary":self.boundary_summary,
				"mismatch_samples":self.samples,"mismatch_samples_omitted":mismatched.saturating_sub(self.samples.len() as u64),
				"disposition_counts":dispositions,"unknown_events":projection.unknown_events,
				"malformed_events":projection.malformed_events,"warnings":projection.warnings,
				"final_category_complete":projection.inventory_complete,
				"scope":"Local copied history only. Differences may reflect missing sessions or game activity outside the supplied files; matches are not live server confirmation."
			}))?
		);
		Ok(())
	}
}

/// # Errors
/// Returns configuration or operation errors from this command.
pub fn run_audit(input: Vec<std::ffi::OsString>) -> Result<()> {
	let args = Args::parse_from(input);
	let files = journal_files(&args.journal_dir)?;
	let mut projection = Projection {
		parser_version: MATERIAL_NEUTRAL_PARSER_VERSION,
		..Default::default()
	};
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
	let mut dispositions = BTreeMap::<&str, u64>::new();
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
				"source bytes exceed audit bound"
			);
			ensure!(
				size <= MAX_RECORD_BYTES,
				"journal record exceeds audit bound"
			);
			if !raw.ends_with(b"\n") {
				partial_tail_bytes += size as u64;
				break;
			}
			ensure!(
				projection.processed_through < args.max_records,
				"records exceed audit bound"
			);
			let sequence = projection.processed_through + 1;
			let parsed = serde_json::from_slice::<Value>(&raw).ok();
			if let Some(value) = &parsed {
				audit.before_record(
					&projection,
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
			let disposition = match parsed {
				Some(value) => projection.apply_parsed(&value, &stored),
				None => projection.malformed_record(),
			};
			*dispositions.entry(disposition).or_default() += 1;
			audit.after_record(&projection, sequence)?;
			projection.processed_through = sequence;
			// This audit needs materials only. Drop unrelated dossiers and
			// enforce the existing checkpoint envelope after every record.
			drop(std::mem::take(&mut projection.exploration));
			drop(std::mem::take(&mut projection.body_context));
			projection.confirmed_location = None;
			encode_checkpoint(&projection, &bounds)
				.map_err(|_| anyhow::anyhow!("material projection exceeds audit bounds"))?;
			offset += size as u64;
		}
	}
	audit.report(
		files.len(),
		source_bytes,
		partial_tail_bytes,
		&projection,
		&dispositions,
	)
}
