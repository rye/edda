//! Darwin's bulk metadata syscall avoids a separate stat syscall for every
//! retained queue record. No cached sizes: each audit still visits every entry.
//! Directories and unsupported file attributes use the portable stat path.
use super::{allocated_until, check_deadline, vanished};
use anyhow::{Context, Result, ensure};
use std::{
	collections::HashSet,
	ffi::OsStr,
	fs::{File, OpenOptions},
	io,
	os::{fd::AsRawFd, unix::ffi::OsStrExt, unix::fs::OpenOptionsExt},
	path::Path,
	time::Instant,
};

// ATTR_CMN_ERROR is absent from libc's constants. See sys/attr.h and
// getattrlistbulk(2): returned attributes and per-entry error precede NAME.
const ATTR_CMN_ERROR: u32 = 0x2000_0000;
const COMMON: u32 = libc::ATTR_CMN_RETURNED_ATTRS
	| ATTR_CMN_ERROR
	| libc::ATTR_CMN_NAME
	| libc::ATTR_CMN_DEVID
	| libc::ATTR_CMN_OBJTYPE
	| libc::ATTR_CMN_FILEID;
const IDENTITY: u32 =
	libc::ATTR_CMN_NAME | libc::ATTR_CMN_DEVID | libc::ATTR_CMN_OBJTYPE | libc::ATTR_CMN_FILEID;
const VREG: u32 = 1; // enum vtype in sys/vnode.h
const VLNK: u32 = 5;
const FIXED_BYTES: usize = 52;

struct Entry<'a> {
	name: &'a OsStr,
	common: u32,
	file: u32,
	error: i32,
	dev: u64,
	kind: u32,
	ino: u64,
	allocated: i64,
}

fn u32_at(bytes: &[u8], offset: usize) -> Result<u32> {
	Ok(u32::from_ne_bytes(
		bytes
			.get(offset..offset + 4)
			.context("short bulk metadata")?
			.try_into()?,
	))
}

fn i32_at(bytes: &[u8], offset: usize) -> Result<i32> {
	Ok(i32::from_ne_bytes(u32_at(bytes, offset)?.to_ne_bytes()))
}

fn parse(bytes: &[u8]) -> Result<Entry<'_>> {
	// Darwin packs fields on four-byte boundaries. FSOPT_PACK_INVAL_ATTRS
	// reserves missing common attributes, but directory entries still omit the
	// entire file attribute group (even with that option).
	ensure!(bytes.len() >= FIXED_BYTES, "short bulk metadata record");
	let common = u32_at(bytes, 4)?;
	ensure!(
		common & libc::ATTR_CMN_NAME != 0,
		"bulk metadata missing name"
	);
	let start = 28i64
		.checked_add(i64::from(i32_at(bytes, 28)?))
		.context("bulk name offset overflow")?;
	let start = usize::try_from(start).context("negative bulk name offset")?;
	let end = start
		.checked_add(u32_at(bytes, 32)? as usize)
		.context("bulk name size overflow")?;
	let file = u32_at(bytes, 16)?;
	let allocated = if file & libc::ATTR_FILE_ALLOCSIZE != 0 {
		ensure!(
			start >= FIXED_BYTES + 8,
			"bulk name overlaps file allocation"
		);
		i64::from_ne_bytes(
			bytes
				.get(52..60)
				.context("missing file allocation")?
				.try_into()?,
		)
	} else {
		0
	};
	ensure!(start >= FIXED_BYTES, "bulk name overlaps fixed attributes");
	let name = bytes.get(start..end).context("bulk name outside record")?;
	let name = name.strip_suffix(&[0]).context("unterminated bulk name")?;
	ensure!(
		!name.is_empty() && !name.contains(&0) && !name.contains(&b'/'),
		"invalid bulk name"
	);
	Ok(Entry {
		name: OsStr::from_bytes(name),
		common,
		file,
		error: i32_at(bytes, 24)?,
		dev: u64::from_ne_bytes(i64::from(i32_at(bytes, 36)?).to_ne_bytes()),
		kind: u32_at(bytes, 40)?,
		ino: u64::from_ne_bytes(bytes[44..52].try_into()?),
		allocated,
	})
}

pub(super) fn directory_allocated(
	path: &Path,
	seen: &mut HashSet<(u64, u64)>,
	deadline: Option<Instant>,
) -> Result<Option<u64>> {
	let dir: File = OpenOptions::new()
		.read(true)
		.custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
		.open(path)?;
	let mut attrs = libc::attrlist {
		bitmapcount: libc::ATTR_BIT_MAP_COUNT,
		reserved: 0,
		commonattr: COMMON,
		volattr: 0,
		dirattr: 0,
		fileattr: libc::ATTR_FILE_ALLOCSIZE,
		forkattr: 0,
	};
	let mut buffer = vec![0u8; 64 * 1024];
	let mut bytes = 0u64;
	let mut first = true;
	loop {
		check_deadline(deadline)?;
		// SAFETY: fd belongs to an open directory; attrs is fully initialized;
		// buffer is writable for the specified length. Parsing uses checked slices
		// rather than casting potentially unaligned kernel records to Rust structs.
		let count = unsafe {
			libc::getattrlistbulk(
				dir.as_raw_fd(),
				(&raw mut attrs).cast(),
				buffer.as_mut_ptr().cast(),
				buffer.len(),
				u64::from(libc::FSOPT_PACK_INVAL_ATTRS),
			)
		};
		if count < 0 {
			let e = io::Error::last_os_error();
			// A filesystem without bulk metadata support keeps the original walk.
			// Never fall back after charging entries, which would omit/double-count.
			if first
				&& matches!(
					e.raw_os_error(),
					Some(libc::ENOTSUP | libc::ENOSYS | libc::EINVAL)
				) {
				return Ok(None);
			}
			return Err(e).context("getattrlistbulk storage audit");
		}
		if count == 0 {
			return Ok(Some(bytes));
		}
		first = false;
		let mut offset = 0usize;
		for _ in 0..count {
			check_deadline(deadline)?;
			let length = u32_at(&buffer, offset)? as usize;
			ensure!(length >= FIXED_BYTES, "invalid bulk metadata length");
			let end = offset
				.checked_add(length)
				.context("bulk record size overflow")?;
			let entry = parse(
				buffer
					.get(offset..end)
					.context("bulk record outside buffer")?,
			)?;
			offset = end;
			if entry.common & ATTR_CMN_ERROR != 0 && entry.error != 0 {
				if entry.error == libc::ENOENT {
					continue;
				}
				return Err(io::Error::from_raw_os_error(entry.error))
					.context("bulk entry storage audit");
			}
			if entry.name == "." || entry.name == ".." {
				continue;
			}
			ensure!(
				entry.common & libc::ATTR_CMN_OBJTYPE == 0 || entry.kind != VLNK,
				"budget paths must not contain symlinks: {}",
				path.join(entry.name).display()
			);
			let n = if entry.common & IDENTITY == IDENTITY
				&& entry.kind == VREG
				&& entry.file & libc::ATTR_FILE_ALLOCSIZE != 0
			{
				let allocation =
					u64::try_from(entry.allocated).context("negative file allocation")?;
				if seen.insert((entry.dev, entry.ino)) {
					allocation
				} else {
					0
				}
			} else {
				match allocated_until(&path.join(entry.name), seen, deadline) {
					Ok(n) => n,
					Err(e) if vanished(&e) => 0,
					Err(e) => return Err(e),
				}
			};
			bytes = bytes.checked_add(n).context("allocation overflow")?;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::budget::allocated;
	use std::{fs, os::unix::fs::MetadataExt, time::Instant};

	// Independent reference using stat for every inode, as before the bulk path.
	fn stat_allocated(path: &Path, seen: &mut HashSet<(u64, u64)>) -> Result<u64> {
		let m = fs::symlink_metadata(path)?;
		ensure!(!m.file_type().is_symlink(), "symlink");
		if !seen.insert((m.dev(), m.ino())) {
			return Ok(0);
		}
		let mut n = m.blocks() * 512;
		if m.is_dir() {
			for e in fs::read_dir(path)? {
				match stat_allocated(&e?.path(), seen) {
					Ok(m) => n += m,
					Err(e) if vanished(&e) => {}
					Err(e) => return Err(e),
				}
			}
		}
		Ok(n)
	}

	#[test]
	fn bulk_matches_stat_for_multiple_buffers_sparse_files_and_hardlinks() -> Result<()> {
		let d = tempfile::tempdir()?;
		fs::create_dir(d.path().join("nested"))?;
		fs::create_dir(d.path().join("empty"))?;
		for i in 0..2048 {
			fs::write(d.path().join(format!("{i:020}.json")), vec![0u8; i % 10000])?;
		}
		fs::hard_link(
			d.path().join("00000000000000000020.json"),
			d.path().join("nested/adopted"),
		)?;
		File::create(d.path().join("nested/sparse"))?.set_len(1024 * 1024 * 1024)?;
		fs::write(d.path().join("é-银河-🚀"), vec![1u8; 10000])?;
		let mut slow_seen = HashSet::new();
		let slow = stat_allocated(d.path(), &mut slow_seen)?;
		let mut fast_seen = HashSet::new();
		let fast = allocated(d.path(), &mut fast_seen)?;
		assert_eq!(fast, slow);
		assert_eq!(fast_seen, slow_seen);
		assert_eq!(allocated(&d.path().join("nested"), &mut fast_seen)?, 0);
		assert!(directory_allocated(d.path(), &mut HashSet::new(), None)?.is_some());
		std::os::unix::fs::symlink("empty", d.path().join("link"))?;
		assert!(allocated(d.path(), &mut HashSet::new()).is_err());
		Ok(())
	}

	#[test]
	fn rejects_malformed_bulk_records() -> Result<()> {
		let mut valid = vec![0u8; 68];
		valid[4..8].copy_from_slice(&COMMON.to_ne_bytes());
		valid[28..32].copy_from_slice(&32i32.to_ne_bytes());
		valid[32..36].copy_from_slice(&4u32.to_ne_bytes());
		valid[60..64].copy_from_slice(b"abc\0");
		assert_eq!(parse(&valid)?.name, "abc");
		for (offset, value) in [(28, u32::MAX), (28, u32::MAX / 2), (32, u32::MAX), (32, 0)] {
			let mut bad = valid.clone();
			bad[offset..offset + 4].copy_from_slice(&value.to_ne_bytes());
			assert!(parse(&bad).is_err());
		}
		for name in [b"../\0", b"a\0b\0", b"abcd"] {
			let mut bad = valid.clone();
			bad[60..64].copy_from_slice(name);
			assert!(parse(&bad).is_err());
		}
		assert!(parse(&valid[..FIXED_BYTES - 1]).is_err());
		Ok(())
	}

	#[test]
	#[ignore = "read-only retained-tree benchmark; set EDDINGTON_BUDGET_BENCH_PATH"]
	fn retained_tree_measurement() -> Result<()> {
		let path = edd_config::environment("EDDINGTON_BUDGET_BENCH_PATH")
			.context("set EDDINGTON_BUDGET_BENCH_PATH")?;
		let path = Path::new(&path);
		let started = Instant::now();
		let mut seen = HashSet::new();
		let bytes = allocated(path, &mut seen)?;
		eprintln!(
			"bulk audit: {}ms, {} inodes, {} allocated bytes",
			started.elapsed().as_millis(),
			seen.len(),
			bytes
		);
		Ok(())
	}
}
