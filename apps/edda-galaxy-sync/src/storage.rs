use anyhow::Result;
use fs2::FileExt;
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
	fs::{self, File, OpenOptions},
	io::{Read, Write},
	path::{Path, PathBuf},
};

pub fn sync_dir(p: &Path) -> Result<()> {
	File::open(p)?.sync_all()?;
	Ok(())
}
pub fn atomic<T: Serialize>(p: &Path, value: &T) -> Result<()> {
	let tmp = p.with_extension("tmp");
	let mut f = File::create(&tmp)?;
	serde_json::to_writer(&mut f, value)?;
	f.write_all(b"\n")?;
	f.sync_all()?;
	fs::rename(tmp, p)?;
	sync_dir(p.parent().unwrap())
}
pub fn atomic_raw(p: &Path, bytes: &[u8]) -> Result<()> {
	let tmp = p.with_extension("tmp");
	let mut f = File::create(&tmp)?;
	f.write_all(bytes)?;
	f.sync_all()?;
	fs::rename(tmp, p)?;
	sync_dir(p.parent().unwrap())
}
pub fn load<T: DeserializeOwned>(p: &Path) -> Result<T> {
	Ok(serde_json::from_reader(File::open(p)?)?)
}
pub fn lock(root: &Path, name: &str) -> Result<File> {
	let f = OpenOptions::new()
		.create(true)
		.truncate(false)
		.read(true)
		.write(true)
		.open(root.join(name))?;
	f.try_lock_exclusive()?;
	Ok(f)
}
pub fn hash(p: &Path) -> Result<String> {
	let mut f = File::open(p)?;
	let mut h = Sha256::new();
	let mut buf = [0; 65536];
	loop {
		let n = f.read(&mut buf)?;
		if n == 0 {
			break;
		}
		h.update(&buf[..n]);
	}
	Ok(format!("{:x}", h.finalize()))
}
pub fn records(root: &Path) -> Result<Vec<(u64, PathBuf)>> {
	let mut out = Vec::new();
	for e in fs::read_dir(root.join("queue"))? {
		let p = e?.path();
		if p.extension().is_some_and(|s| s == "json") {
			let n = p.file_stem().unwrap().to_str().unwrap().parse()?;
			out.push((n, p));
		}
	}
	out.sort_by_key(|x| x.0);
	Ok(out)
}
pub fn ack(root: &Path) -> Result<u64> {
	let p = root.join("ack.json");
	if p.exists() { load(&p) } else { Ok(0) }
}
pub use crate::spool::{Queue, Reader};

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn durable_reopen_ack_and_quota() -> Result<()> {
		let d = tempfile::tempdir()?;
		crate::spool::initialize(d.path())?;
		{
			let mut q = Queue::open(d.path(), 100, 0)?;
			assert_eq!(q.push(&serde_json::json!({"x":1}))?, 1);
			assert!(Queue::open(d.path(), 100, 0).is_err());
		}
		atomic(&d.path().join("ack.json"), &1u64)?;
		Reader::open(d.path())?.cleanup(d.path(), 1, 0, 100, true)?;
		let mut q = Queue::open(d.path(), 10, 0)?;
		assert_eq!(q.push(&serde_json::json!({"x":2}))?, 2);
		assert!(q.push(&serde_json::json!({"x":3})).is_err());
		Ok(())
	}
}

/// A future timestamp is never eligible; metadata failures fail closed.
pub fn old_enough(path: &Path, seconds: u64, now: std::time::SystemTime) -> Result<bool> {
	Ok(now
		.duration_since(path.metadata()?.modified()?)
		.is_ok_and(|age| age.as_secs() >= seconds))
}

#[cfg(test)]
mod retention_tests {
	use super::*;
	#[test]
	fn retention_boundary_and_future_file() -> Result<()> {
		let d = tempfile::tempdir()?;
		let p = d.path().join("row");
		let f = File::create(&p)?;
		let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(100000);
		f.set_modified(stamp)?;
		assert!(!old_enough(
			&p,
			86400,
			stamp + std::time::Duration::from_secs(86399)
		)?);
		assert!(old_enough(
			&p,
			86400,
			stamp + std::time::Duration::from_secs(86400)
		)?);
		assert!(!old_enough(
			&p,
			86400,
			stamp - std::time::Duration::from_secs(1)
		)?);
		assert!(old_enough(&d.path().join("missing"), 86400, stamp).is_err());
		Ok(())
	}
}
