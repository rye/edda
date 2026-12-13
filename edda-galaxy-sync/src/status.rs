use crate::{
	scope::Scope,
	spool::{QueueSummary, Reader},
	storage::{self, load},
};
use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

const SCHEMA_SAMPLE_LIMIT: usize = 1000;

#[derive(Serialize)]
struct StateReport {
	state_file: &'static str,
	state: Value,
}

#[derive(Serialize)]
struct ScopeReport {
	scope: Option<Scope>,
	scope_form: Option<&'static str>,
	coverage: &'static str,
}

#[derive(Serialize)]
struct PendingReport {
	pending_schema_sample_limit: usize,
	pending_by_schema: BTreeMap<String, u64>,
	wire_rejected_retained: usize,
	projector_quarantine_files_including_sidecars: usize,
}

#[derive(Serialize)]
struct QueueReport {
	#[serde(flatten)]
	summary: QueueSummary,
	ack: u64,
	free_bytes: u64,
	loss: &'static str,
}

pub fn print_local(root: &Path) -> Result<()> {
	// Emit each line as its evidence is read so a later error preserves prior output.
	for state_file in [
		"worker-state.json",
		"maintenance.json",
		"catch-up-state.json",
	] {
		let path = root.join(state_file);
		if path.exists() {
			let report = StateReport {
				state_file,
				state: load(&path)?,
			};
			println!("{}", json!(report));
		}
	}
	let scope = Scope::load_optional(root)?;
	let coverage = match scope {
		Some(Scope::Box { .. }) => "bounded axis-aligned box; partial published observations",
		Some(Scope::All { .. }) => "galaxy-wide; partial published observations",
		None => "scope unconfigured",
	};
	let scope = ScopeReport {
		scope_form: scope.as_ref().map(Scope::form),
		scope,
		coverage,
	};
	println!("{}", json!(scope));

	let queue = Reader::open(root)?;
	let ack = storage::ack(root)?;
	let mut pending_by_schema = BTreeMap::<String, u64>::new();
	for key in queue.pending_schemas(ack, SCHEMA_SAMPLE_LIMIT)? {
		*pending_by_schema.entry(key).or_default() += 1;
	}
	let pending = PendingReport {
		pending_schema_sample_limit: SCHEMA_SAMPLE_LIMIT,
		pending_by_schema,
		wire_rejected_retained: count_files(&root.join("rejected"), "zlib")?,
		projector_quarantine_files_including_sidecars: count_files(
			&root.join("quarantine"),
			"json",
		)?,
	};
	println!("{}", json!(pending));

	let report = QueueReport {
		summary: queue.summary(ack)?,
		ack,
		free_bytes: fs2::available_space(root)?,
		loss: "PUB/SUB delivery is unacknowledged; see capture-events.jsonl",
	};
	println!("{}", json!(report));
	Ok(())
}

fn count_files(path: &Path, extension: &str) -> Result<usize> {
	if !path.exists() {
		return Ok(0);
	}
	Ok(fs::read_dir(path)?
		.filter_map(Result::ok)
		.filter(|entry| entry.path().extension().is_some_and(|x| x == extension))
		.count())
}
