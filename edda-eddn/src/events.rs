use crate::storage::{self, atomic};
use anyhow::{Result, ensure};
use serde_json::json;
use std::{fs, path::Path};

pub fn event(root: &Path, kind: &str, detail: &str) -> Result<()> {
	event_at(root, kind, detail, chrono::Utc::now())
}
pub fn event_at(
	root: &Path,
	kind: &str,
	detail: &str,
	at: chrono::DateTime<chrono::Utc>,
) -> Result<()> {
	write_capture_event(root, kind, detail, at, None)
}

pub(crate) fn write_capture_event(
	root: &Path,
	kind: &str,
	detail: &str,
	at: chrono::DateTime<chrono::Utc>,
	last_durable_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<()> {
	use std::io::{Read, Seek, SeekFrom, Write};
	let mut f = fs::OpenOptions::new()
		.create(true)
		.read(true)
		.append(true)
		.open(root.join("capture-events.jsonl"))?;
	// Append the complete JSON line in one write.
	let mut event = json!({"at":at,"kind":kind,"detail":detail,"coverage":"EDDN PUB/SUB has no replay or sequence guarantee; loss may be unmeasurable"});
	if let Some(last_durable_at) = last_durable_at {
		event["last_durable_at"] = json!(last_durable_at);
	}
	let mut last = *b"\n";
	if f.metadata()?.len() > 0 {
		f.seek(SeekFrom::End(-1))?;
		f.read_exact(&mut last)?;
	}
	// Preserve the next event if a process died partway through an append.
	let prefix = if last == *b"\n" { "" } else { "\n" };
	let line = format!("{prefix}{event}\n");
	f.write_all(line.as_bytes())?;
	f.sync_all()?;
	eprintln!("{kind}: {detail}");
	Ok(())
}

pub fn retain_rejected(root: &Path, data: &[u8], error: &str, reserve: u64) -> Result<()> {
	use std::io::Write;
	let dir = root.join("rejected");
	fs::create_dir_all(&dir)?;
	let bytes = fs::read_dir(&dir)?.try_fold(0u64, |n, e| {
		Ok::<_, anyhow::Error>(n + e?.metadata()?.len())
	})?;
	ensure!(
		bytes.saturating_add(data.len() as u64) < 64 * 1024 * 1024,
		"LOSS RISK: wire rejection quarantine full; capture stopped"
	);
	ensure!(
		fs2::available_space(root)?
			>= reserve
				.saturating_add(data.len() as u64)
				.saturating_add(4096),
		"LOSS RISK: rejection disk reserve reached"
	);
	let name = format!("{}", chrono::Utc::now().timestamp_nanos_opt().unwrap());
	let p = dir.join(format!("{name}.zlib"));
	let mut f = fs::OpenOptions::new()
		.write(true)
		.create_new(true)
		.open(&p)?;
	f.write_all(data)?;
	f.sync_all()?;
	storage::sync_dir(&dir)?;
	atomic(
		&p.with_extension("error.json"),
		&json!({"at":chrono::Utc::now(),"error":error,"compressed_bytes":data.len(),"schema":"unknown (decompression/JSON rejected)","retained":p}),
	)?;
	event(
		root,
		"rejected",
		&format!("{error}; retained {}", p.display()),
	)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn rejected_wire_is_durable_and_bounded() -> Result<()> {
		let d = tempfile::tempdir()?;
		retain_rejected(d.path(), b"broken", "fixture", 0)?;
		assert_eq!(fs::read_dir(d.path().join("rejected"))?.count(), 2);
		assert!(retain_rejected(d.path(), b"x", "fixture", u64::MAX - 4096).is_err());
		Ok(())
	}
}
