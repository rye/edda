use serde::Deserialize;
use serde_json::{Value, json};
use std::{
	collections::BTreeMap,
	ffi::OsStr,
	fs::{self, OpenOptions},
	io::{self, Read},
	path::Path,
	time::{Instant, UNIX_EPOCH},
};

const MAX_FILES: usize = 64;
const MAX_ENTRIES: usize = 256;
const MAX_BYTES: u64 = 256 * 1024;

#[derive(Deserialize)]
struct Checkpoint {
	ordinal: u64,
	selected: Option<u64>,
	outside: Option<u64>,
	deferred: Option<u64>,
	complete: Option<bool>,
	skipped_future_patches: Option<u64>,
	scope_hash: Option<String>,
}

impl Checkpoint {
	fn counters(&self) -> [Option<u64>; 5] {
		[
			Some(self.ordinal),
			self.selected,
			self.outside,
			self.deferred,
			self.skipped_future_patches,
		]
	}
}

struct Sample {
	checkpoint: Checkpoint,
	file_identity: Option<(u64, u64)>,
	modified_at_unix: Option<u64>,
}

#[expect(
	clippy::cast_precision_loss,
	reason = "the displayed rate is an approximate floating-point estimate"
)]
fn rate(
	previous: Option<(&Sample, Instant)>,
	current: Option<&Sample>,
	now: Instant,
) -> (Option<f64>, bool) {
	let (Some((previous, at)), Some(current)) = (previous, current) else {
		return (None, false);
	};
	let old = &previous.checkpoint;
	let new = &current.checkpoint;
	let published_progress = new.ordinal > old.ordinal
		|| (new.ordinal == old.ordinal
			&& old.complete == Some(false)
			&& new.complete == Some(true));
	// The sync worker writes a new inode on every atomic publication. A
	// forward publication with consistent counters still tracks the same run.
	let restarted = old.scope_hash != new.scope_hash
		|| (old.complete == Some(true) && new.complete == Some(false))
		|| (previous.file_identity != current.file_identity && !published_progress)
		|| old
			.counters()
			.into_iter()
			.zip(new.counters())
			.any(|(a, b)| a.zip(b).is_some_and(|(a, b)| b < a));
	let seconds = now.saturating_duration_since(at).as_secs_f64();
	if restarted || new.complete != Some(false) || seconds == 0.0 {
		return (None, restarted);
	}
	(Some((new.ordinal - old.ordinal) as f64 / seconds), false)
}

#[derive(Default)]
pub(super) struct Tracker {
	previous: BTreeMap<String, (Sample, Instant)>,
}

#[derive(Clone, Copy)]
enum ReadStatus {
	Missing,
	Unavailable,
}

impl ReadStatus {
	fn label(self) -> &'static str {
		match self {
			Self::Missing => "missing",
			Self::Unavailable => "unavailable",
		}
	}
}

impl From<io::Error> for ReadStatus {
	fn from(error: io::Error) -> Self {
		match error.kind() {
			io::ErrorKind::NotFound => Self::Missing,
			_ => Self::Unavailable,
		}
	}
}

pub(super) struct Scan {
	files: BTreeMap<String, Result<Sample, ReadStatus>>,
	status: Option<ReadStatus>,
	truncated: bool,
}

impl Tracker {
	pub(super) fn record(&mut self, scan: Scan, now: Instant) -> Value {
		let mut previous = std::mem::take(&mut self.previous);
		let mut rows = Vec::new();
		let status = scan.status.map_or("available", ReadStatus::label);
		for (name, result) in scan.files {
			let old = previous.remove(&name);
			match result {
				Ok(sample) => {
					let (per_second, restarted) = rate(
						old.as_ref().map(|(sample, at)| (sample, *at)),
						Some(&sample),
						now,
					);
					let checkpoint = &sample.checkpoint;
					rows.push(json!({
						"name":name, "status":"available",
						"ordinal":checkpoint.ordinal, "selected":checkpoint.selected,
						"outside":checkpoint.outside, "deferred":checkpoint.deferred,
						"complete":checkpoint.complete, "skipped_future_patches":checkpoint.skipped_future_patches,
						"modified_at_unix":sample.modified_at_unix,
						"items_per_second":per_second, "restarted":restarted,
					}));
					self.previous.insert(name, (sample, now));
				}
				Err(error) => rows.push(json!({"name":name,"status":error.label()})),
			}
		}
		if !scan.truncated && !matches!(scan.status, Some(ReadStatus::Unavailable)) {
			rows.extend(
				previous
					.into_keys()
					.map(|name| json!({"name":name,"status":"missing"})),
			);
		}
		json!({"status":status,"truncated":scan.truncated,"imports":rows})
	}
}

pub(super) fn scan(root: &Path) -> Scan {
	let mut scan = Scan {
		files: BTreeMap::new(),
		status: None,
		truncated: false,
	};
	if let Err(status) = scan_dir(&root.join("imports"), &mut scan) {
		scan.status = Some(status);
	}
	if scan.files.is_empty() && scan.status.is_none() && !scan.truncated {
		scan.status = Some(ReadStatus::Missing);
	}
	scan
}

fn scan_dir(dir: &Path, scan: &mut Scan) -> Result<(), ReadStatus> {
	if !fs::symlink_metadata(dir)?.is_dir() {
		return Err(ReadStatus::Unavailable);
	}
	let mut paths = Vec::new();
	for (index, entry) in fs::read_dir(dir)?.enumerate() {
		if index == MAX_ENTRIES {
			scan.truncated = true;
			break;
		}
		let entry = entry?;
		let path = entry.path();
		if path.extension() == Some(OsStr::new("json"))
			&& let Some(name) = entry.file_name().to_str()
		{
			paths.push((name.to_owned(), path));
		}
	}
	paths.sort_unstable();
	scan.truncated |= paths.len() > MAX_FILES;
	for (name, path) in paths.into_iter().take(MAX_FILES) {
		scan.files.insert(name, read(&path));
	}
	Ok(())
}

fn read(path: &Path) -> Result<Sample, ReadStatus> {
	if !fs::symlink_metadata(path)?.is_file() {
		return Err(ReadStatus::Unavailable);
	}
	let mut options = OpenOptions::new();
	options.read(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
	}
	let file = options.open(path)?;
	let metadata = file.metadata()?;
	if !metadata.is_file() || metadata.len() > MAX_BYTES {
		return Err(ReadStatus::Unavailable);
	}
	let mut bytes = Vec::new();
	file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
	if bytes.len() as u64 > MAX_BYTES {
		return Err(ReadStatus::Unavailable);
	}
	#[cfg(unix)]
	let file_identity = {
		use std::os::unix::fs::MetadataExt;
		Some((metadata.dev(), metadata.ino()))
	};
	#[cfg(not(unix))]
	let file_identity = None;
	Ok(Sample {
		checkpoint: serde_json::from_slice(&bytes).map_err(|_malformed| ReadStatus::Unavailable)?,
		file_identity,
		modified_at_unix: metadata
			.modified()
			.ok()
			.and_then(|time| time.duration_since(UNIX_EPOCH).ok())
			.map(|time| time.as_secs()),
	})
}

#[cfg(test)]
mod tests;
