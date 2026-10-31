//! Bounded, local-only diagnostics over copied source journals. No transport,
//! SQL connection, archive writes, receipt claims or checkpoint changes.
use anyhow::{Result, ensure};
use clap::Parser;
use edda_commander::{
    CheckpointBounds, EXPANDED_PARSER_VERSION, Projection, ReconciliationStatus, StoredRecord,
    encode_checkpoint,
};
use edda_journal_protocol::{JournalRecord, MAX_RECORD_BYTES};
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
fn main() -> Result<()> {
    let args = Args::parse();
    let mut files = Vec::new();
    for entry in fs::read_dir(&args.journal_dir)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with("Journal.") && name.ends_with(".log"))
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
    let mut projection = Projection {
        parser_version: EXPANDED_PARSER_VERSION,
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
    let mut summary = BTreeMap::<&str, u64>::new();
    let mut samples = Vec::new();
    let mut dispositions = BTreeMap::<&str, u64>::new();
    let mut latest_session_start = None::<u64>;
    let mut previous_snapshots = BTreeMap::<&str, (u64, usize)>::new();
    let mut interval_events = BTreeMap::<&str, BTreeMap<String, u64>>::new();
    let mut boundary_summary = BTreeMap::<&str, BTreeMap<&str, u64>>::new();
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
                if value.get("event").and_then(Value::as_str) == Some("Commander") {
                    latest_session_start = Some(sequence);
                }
                for result in projection.reconcile_materials(value) {
                    let label = match result.status {
                        ReconciliationStatus::Match => "matched",
                        ReconciliationStatus::Mismatch => "mismatched",
                        ReconciliationStatus::Unverifiable => "unverifiable",
                        ReconciliationStatus::InvalidSnapshot => "invalid_snapshot",
                    };
                    *summary.entry(label).or_default() += 1;
                    let previous = previous_snapshots.get(result.category).copied();
                    let session_started = previous
                        .map(|(prior, _)| latest_session_start.is_some_and(|start| start > prior));
                    let boundary = match session_started {
                        None => "no_prior_snapshot",
                        Some(true) => "session_start_since_prior_snapshot",
                        Some(false) => "no_session_start_since_prior_snapshot",
                    };
                    *boundary_summary
                        .entry(boundary)
                        .or_default()
                        .entry(label)
                        .or_default() += 1;
                    if result.status == ReconciliationStatus::Mismatch
                        && samples.len() < (args.max_samples as usize)
                    {
                        samples.push(json!({"sequence":sequence,"category":result.category,
                            "different_materials":result.differences.len(),
                            "differences":result.differences.iter().take(20).collect::<Vec<_>>(),
                            "interval": {
                                "previous_snapshot_sequence":previous.map(|(prior,_)|prior),
                                "latest_session_start_sequence":latest_session_start,
                                "session_start_since_prior_snapshot":session_started,
                                "file_changed_since_prior_snapshot":previous.map(|(_,file)|file != file_index),
                                "material_event_counts":interval_events.get(result.category).cloned().unwrap_or_default(),
                                "last_inventory_event":projection.inventory_evidence.as_ref()
                                    .and_then(|evidence|evidence.categories.get(result.category))
                                    .map(|evidence|json!({"sequence":evidence.sequence,"event_kind":evidence.event_kind}))
                            }}));
                    }
                    previous_snapshots.insert(result.category, (sequence, file_index));
                    interval_events.remove(result.category);
                }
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
                            *interval_events
                                .entry(category)
                                .or_default()
                                .entry(kind.to_owned())
                                .or_default() += 1;
                        }
                    }
                }
            }
            projection.processed_through = sequence;
            // This audit needs materials only. Drop unrelated dossiers and
            // enforce the existing checkpoint envelope after every record.
            projection.exploration = Default::default();
            projection.body_context = Default::default();
            projection.confirmed_location = None;
            encode_checkpoint(&projection, &bounds)
                .map_err(|_| anyhow::anyhow!("material projection exceeds audit bounds"))?;
            offset += size as u64;
        }
    }
    let mismatched = summary.get("mismatched").copied().unwrap_or(0);
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "schema_version":2,"parser_version":EXPANDED_PARSER_VERSION,"status":"completed",
            "files":files.len(),"source_bytes":source_bytes,"complete_records":projection.processed_through,
            "partial_tail_bytes":partial_tail_bytes,"snapshot_categories":summary,
            "snapshot_categories_by_session_boundary":boundary_summary,
            "mismatch_samples":samples,"mismatch_samples_omitted":mismatched.saturating_sub(samples.len() as u64),
            "disposition_counts":dispositions,"unknown_events":projection.unknown_events,
            "malformed_events":projection.malformed_events,"warnings":projection.warnings,
            "final_category_complete":projection.inventory_complete,
            "scope":"Local copied history only. Differences may reflect missing sessions or game activity outside the supplied files; matches are not live server confirmation."
        }))?
    );
    Ok(())
}
