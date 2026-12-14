//! Locks on the queue's WAL-index that SQLite failed to release.
//!
//! SQLite ignores a refused unlock. The transaction has ended, but the process
//! keeps the lock, and nobody can write to the queue. SQLite shares these locks
//! between all connections of a process to one file, and they go away only when
//! the last of those connections closes. Their positions are part of SQLite's
//! documented file format.
use anyhow::Result;
use std::{
	fs::{self, File},
	path::{Path, PathBuf},
	sync::{
		Arc, Mutex, MutexGuard, PoisonError,
		atomic::{AtomicBool, Ordering::Relaxed},
	},
	time::{Duration, Instant},
};

pub(crate) const ALL: &[u8] = &[120, 121, 122, 123, 124, 125, 126, 127];
/// Locks a write transaction uses. A checkpoint by another connection of this
/// process may hold the remaining ones for long.
pub(crate) const WRITE: &[u8] = &[120, 122, 124, 125, 126, 127];
pub(crate) const CHECKPOINT: &[u8] = &[121, 123];

/// Other connections of this process take these locks only for a moment, for
/// example while a reader rebuilds the index.
const MOMENT: Duration = Duration::from_millis(250);

/// The operation is over, but this process still holds one of its locks.
#[derive(Debug)]
pub struct Leaked;

impl std::fmt::Display for Leaked {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("SQLite could not release a lock on the queue")
	}
}

impl std::error::Error for Leaked {}

/// This process's own descriptor for one WAL-index.
pub(crate) struct Index {
	pub(crate) file: Mutex<File>,
	writing: Mutex<()>,
	/// The filesystem does not say which locks this process holds.
	blind: AtomicBool,
}

/// The WAL-index of the queue in `root`.
pub(crate) fn path(root: &Path) -> PathBuf {
	root.join("queue.sqlite-shm")
}

/// POSIX drops all of a process's locks on a file when any descriptor for it
/// closes. SQLite locks this file, so its descriptor stays open and reopened
/// connections share it. It may close once the file is deleted: SQLite does
/// that only when no connection is left.
#[cfg(unix)]
pub(crate) fn open(path: &Path) -> Result<Arc<Index>> {
	use std::{collections::HashMap, os::unix::fs::MetadataExt};
	type Open = HashMap<(u64, u64), Arc<Index>>;
	static OPEN: Mutex<Option<Open>> = Mutex::new(None);
	let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
	let open = open.get_or_insert_default();
	let metadata = fs::metadata(path)?;
	if let Some(index) = open.get(&(metadata.dev(), metadata.ino())) {
		return Ok(Arc::clone(index));
	}
	open.retain(|_, index| {
		let file = index.file.lock().unwrap_or_else(PoisonError::into_inner);
		file.metadata().map_or(true, |file| file.nlink() > 0)
	});
	let index = Arc::new(Index {
		file: Mutex::new(File::open(path)?),
		writing: Mutex::new(()),
		blind: AtomicBool::new(false),
	});
	let metadata = index.file.lock().unwrap().metadata();
	let metadata = match metadata {
		Ok(metadata) => metadata,
		Err(error) => {
			// It must not close, but cannot be found again either.
			std::mem::forget(index);
			return Err(error.into());
		}
	};
	let key = (metadata.dev(), metadata.ino());
	if let Some(known) = open.get(&key) {
		// The file was replaced meanwhile by one that is already open.
		std::mem::forget(index);
		return Ok(Arc::clone(known));
	}
	open.insert(key, Arc::clone(&index));
	Ok(index)
}

#[cfg(not(unix))]
pub(crate) fn open(path: &Path) -> Result<Arc<Index>> {
	Ok(Arc::new(Index {
		file: Mutex::new(File::open(path)?),
		writing: Mutex::new(()),
		blind: AtomicBool::new(false),
	}))
}

/// Lock types as `flock` holds them.
#[cfg(unix)]
#[allow(
	clippy::cast_possible_truncation,
	reason = "small constants whose type is c_int on Linux and c_short on macOS"
)]
pub(crate) mod kind {
	use libc::c_short;
	pub(crate) const READ: c_short = libc::F_RDLCK as c_short;
	#[cfg(test)]
	pub(crate) const WRITE: c_short = libc::F_WRLCK as c_short;
	#[cfg(any(target_os = "linux", target_os = "macos"))]
	pub(crate) const NONE: c_short = libc::F_UNLCK as c_short;
}

impl Index {
	/// Serialize the write transactions of this process, which exclude each
	/// other anyway. Whoever has the guard and no open transaction knows that
	/// no other one is open either.
	pub(crate) fn writing(&self) -> MutexGuard<'_, ()> {
		self.writing.lock().unwrap_or_else(PoisonError::into_inner)
	}

	/// Whether this process holds one of `locks` exclusively.
	///
	/// An ordinary query ignores the caller's own locks. One that belongs to an
	/// open file description instead of a process reports them.
	#[cfg(any(target_os = "linux", target_os = "macos"))]
	pub(crate) fn held(&self, locks: &[u8]) -> std::io::Result<bool> {
		use std::os::fd::AsRawFd;
		let file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
		for &at in locks {
			// SAFETY: all fields are integers, for which zero is valid. Zero is
			// also `SEEK_SET`.
			let mut query: libc::flock = unsafe { std::mem::zeroed() };
			query.l_type = kind::READ;
			query.l_start = at.into();
			query.l_len = 1;
			// SAFETY: the descriptor is open and `query` outlives the call.
			if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_GETLK, &raw mut query) } != 0 {
				let error = std::io::Error::last_os_error();
				// A filesystem without such queries cannot tell.
				return match error.raw_os_error() {
					Some(libc::EINVAL | libc::ENOTSUP) => {
						self.blind.store(true, Relaxed);
						Ok(false)
					}
					_ => Err(error),
				};
			}
			if query.l_type != kind::NONE
				&& u32::try_from(query.l_pid).is_ok_and(|pid| pid == std::process::id())
			{
				return Ok(true);
			}
		}
		Ok(false)
	}

	/// The error if the system does not let this process use locks at all.
	/// SQLite reports that as a lock held by someone else.
	#[cfg(unix)]
	pub(crate) fn refusal(&self) -> Option<std::io::Error> {
		use std::os::fd::AsRawFd;
		let file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
		// SAFETY: all fields are integers, for which zero is valid. Zero is also
		// `SEEK_SET`.
		let mut query: libc::flock = unsafe { std::mem::zeroed() };
		query.l_type = kind::READ;
		(query.l_start, query.l_len) = (WRITE[0].into(), 1);
		// SAFETY: the descriptor is open and `query` outlives the call.
		if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &raw mut query) } == 0 {
			return None;
		}
		let error = std::io::Error::last_os_error();
		(error.kind() == std::io::ErrorKind::PermissionDenied).then_some(error)
	}

	#[cfg(not(unix))]
	#[expect(clippy::unused_self, reason = "one signature")]
	pub(crate) fn refusal(&self) -> Option<std::io::Error> {
		None
	}

	#[cfg(not(any(target_os = "linux", target_os = "macos")))]
	#[expect(
		clippy::unused_self,
		clippy::unnecessary_wraps,
		reason = "one signature"
	)]
	pub(crate) fn held(&self, _: &[u8]) -> std::io::Result<bool> {
		Ok(false)
	}

	/// Whether [`Self::held`] gives the system's answer.
	pub(crate) fn can_tell(&self) -> bool {
		cfg!(any(target_os = "linux", target_os = "macos")) && !self.blind.load(Relaxed)
	}

	/// [`Self::held`] for longer than any running operation would.
	pub(crate) fn leaked(&self, locks: &[u8]) -> std::io::Result<bool> {
		let deadline = Instant::now() + MOMENT;
		while self.held(locks)? {
			if Instant::now() >= deadline {
				return Ok(true);
			}
			std::thread::sleep(Duration::from_millis(5));
		}
		Ok(false)
	}
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;
	use crate::spool::{self, Queue, Record};
	use rusqlite::{Connection, ffi};
	use std::{
		ffi::{c_int, c_void},
		io::{BufRead, BufReader, Write},
		process::{Child, Command, Stdio},
		sync::atomic::{AtomicPtr, AtomicUsize},
	};

	type ShmLock = unsafe extern "C" fn(*mut ffi::sqlite3_file, c_int, c_int, c_int) -> c_int;
	static REAL: Mutex<Option<ShmLock>> = Mutex::new(None);
	/// The file whose unlocks are refused, and how many more.
	type Refusal = (AtomicPtr<c_void>, AtomicUsize);
	static REFUSED: [Refusal; 8] =
		[const { (AtomicPtr::new(std::ptr::null_mut()), AtomicUsize::new(0)) }; 8];

	unsafe extern "C" fn shm_lock(
		file: *mut ffi::sqlite3_file,
		offset: c_int,
		count: c_int,
		flags: c_int,
	) -> c_int {
		const WRITE_UNLOCK: c_int = ffi::SQLITE_SHM_UNLOCK | ffi::SQLITE_SHM_EXCLUSIVE;
		if offset == 0 && flags == WRITE_UNLOCK {
			for (refused, left) in &REFUSED {
				if refused.load(Relaxed) == file.cast()
					&& left
						.try_update(Relaxed, Relaxed, |left| left.checked_sub(1))
						.is_ok()
				{
					return ffi::SQLITE_IOERR_UNLOCK;
				}
			}
		}
		let real = REAL.lock().unwrap().expect("replaced methods");
		// SAFETY: these are the arguments SQLite passed for this file.
		unsafe { real(file, offset, count, flags) }
	}

	/// Refuse to release the write lock of `db` the next `times`, as a volume
	/// that refuses `fcntl` would.
	pub(crate) fn refuse_unlocks(db: &Connection, times: usize) {
		let mut file: *mut ffi::sqlite3_file = std::ptr::null_mut();
		// SAFETY: the connection is open, and SQLite stores its file pointer.
		// The replaced method table is leaked, so it outlives the file.
		unsafe {
			let code = ffi::sqlite3_file_control(
				db.handle(),
				c"main".as_ptr(),
				ffi::SQLITE_FCNTL_FILE_POINTER,
				(&raw mut file).cast(),
			);
			assert_eq!(code, ffi::SQLITE_OK);
			let methods = (*file).pMethods;
			let mut replaced = std::ptr::read(methods);
			let real = replaced.xShmLock.unwrap();
			if !std::ptr::eq(real as *const (), shm_lock as *const ()) {
				*REAL.lock().unwrap() = Some(real);
				replaced.xShmLock = Some(shm_lock);
				(*file).pMethods = Box::leak(Box::new(replaced));
			}
		}
		let slot = REFUSED
			.iter()
			.find(|(_, left)| left.load(Relaxed) == 0)
			.unwrap();
		slot.0.store(file.cast(), Relaxed);
		slot.1.store(times, Relaxed);
	}

	const ROOT: &str = "EDDA_TEST_OTHER_PROCESS_ROOT";

	/// Another process that writes to the queue, as capture does.
	pub(crate) struct Other {
		child: Child,
		replies: BufReader<std::process::ChildStdout>,
	}

	impl Other {
		pub(crate) fn start(root: &Path) -> Self {
			let mut child = Command::new(std::env::current_exe().unwrap())
				.args([
					"--exact",
					"locks::tests::other_process",
					"--ignored",
					"--nocapture",
				])
				.env(ROOT, root)
				.stdin(Stdio::piped())
				.stdout(Stdio::piped())
				.spawn()
				.unwrap();
			let replies = BufReader::new(child.stdout.take().unwrap());
			Self { child, replies }
		}
		fn ask(&mut self, command: &str) -> String {
			writeln!(self.child.stdin.as_mut().unwrap(), "{command}").unwrap();
			loop {
				let mut line = String::new();
				assert!(self.replies.read_line(&mut line).unwrap() > 0, "{command}");
				if let Some((_, reply)) = line.trim().split_once("reply: ") {
					return reply.into();
				}
			}
		}
		/// Insert one message, or return SQLite's refusal.
		pub(crate) fn insert(&mut self) -> std::result::Result<(), String> {
			match self.ask("insert").as_str() {
				"done" => Ok(()),
				refusal => Err(refusal.into()),
			}
		}
		pub(crate) fn begin(&mut self) {
			assert_eq!(self.ask("begin"), "done");
		}
		pub(crate) fn rollback(&mut self) {
			assert_eq!(self.ask("rollback"), "done");
		}
	}

	impl Drop for Other {
		fn drop(&mut self) {
			let _ = self.child.kill();
			let _ = self.child.wait();
		}
	}

	#[test]
	#[ignore = "the other process of tests that need one"]
	fn other_process() -> Result<()> {
		let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) else {
			return Ok(());
		};
		let holder = spool::connection(&root.join("queue.sqlite"), false)?;
		holder.busy_timeout(Duration::from_millis(100))?;
		for command in std::io::stdin().lines() {
			let result = match command?.as_str() {
				"insert" => (|| {
					let mut queue = Queue::open(&root, u64::MAX / 2, 0)?
						.with_faults(crate::retry::Gate::default(), Duration::from_millis(100))?;
					let record =
						Record::encode(&serde_json::json!({}), std::time::SystemTime::now())?;
					queue.push_batch(&[record]).map(|_| ())
				})(),
				"begin" => holder.execute_batch("BEGIN IMMEDIATE").map_err(Into::into),
				_ => holder.execute_batch("ROLLBACK").map_err(Into::into),
			};
			println!(
				"\nreply: {}",
				result.map_or_else(
					|error: anyhow::Error| format!("{error:#}"),
					|()| "done".into()
				)
			);
		}
		Ok(())
	}

	#[test]
	fn only_own_exclusive_locks_count() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		spool::initialize(root)?;
		let db = spool::connection(&root.join("queue.sqlite"), false)?;
		spool::counters(&db)?;
		let index = open(&path(root))?;
		assert!(!index.held(ALL)?);
		db.execute_batch("BEGIN; SELECT * FROM queue_meta")?;
		assert!(!index.held(ALL)?);
		db.execute_batch("ROLLBACK; BEGIN IMMEDIATE")?;
		assert!(index.held(WRITE)? && !index.held(CHECKPOINT)?);
		db.execute_batch("ROLLBACK")?;
		assert!(!index.held(ALL)?);
		let mut other = Other::start(root);
		other.begin();
		assert!(!index.held(ALL)?);
		other.rollback();
		Ok(())
	}

	#[test]
	fn a_lock_outlives_its_connection_until_the_last_one_closes() -> Result<()> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		spool::initialize(root)?;
		let mut other = Other::start(root);
		let reader = spool::Reader::open(root)?;
		reader.latest()?;
		let db = spool::connection(&root.join("queue.sqlite"), false)?;
		refuse_unlocks(&db, 1);
		db.execute_batch(
			"BEGIN IMMEDIATE; UPDATE queue_meta SET record_count = record_count; COMMIT",
		)?;
		let index = open(&path(root))?;
		assert!(index.held(WRITE)?);
		assert!(other.insert().unwrap_err().contains("locked"));
		drop(db);
		assert!(index.held(WRITE)?);
		assert!(other.insert().is_err());
		drop(reader);
		assert!(!index.held(ALL)?);
		other.insert().map_err(anyhow::Error::msg)?;
		Ok(())
	}
}
