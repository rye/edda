//! The worker's connections to the queue, which close together.
//!
//! A failed operation can leave locks that end only with the last connection
//! of the process ([`crate::locks`]). While they last, capture cannot write.
use crate::{
	executable,
	locks::{self, Leaked},
	outcomes::Ledger,
	retention::Deleter,
	retry::{ExecutableGone, is_refusal},
	spool::{self, Reader},
	writer::Writer,
};
use anyhow::{Result, anyhow};
use std::{
	path::{Path, PathBuf},
	sync::{
		Arc, Mutex, MutexGuard, PoisonError, TryLockError,
		atomic::{AtomicUsize, Ordering::Relaxed},
	},
	time::{Duration, Instant},
};

/// How long other threads may take to finish with their connections. Capture
/// waits far longer before it gives up.
const CLOSE_WAIT: Duration = Duration::from_secs(5);
const CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// The connections to one queue that a worker process shares, so that they can close together.
///
/// A failed operation on the queue can leave a lock behind that lasts until the process has
/// closed all its connections to it. The listener cannot write during that time. A worker
/// therefore makes one `Connections`, uses it for [`read`](Self::read), and passes it to
/// [`Quarantine::sharing`](crate::Quarantine::sharing) and
/// [`Retention::sharing`](crate::retention::Retention::sharing). It runs
/// [`watch`](Self::watch) beside its work and exits when that completes.
///
/// A clone refers to the same connections.
#[derive(Clone)]
pub struct Connections(Arc<Shared>);

impl std::fmt::Debug for Connections {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Connections")
			.field("root", &self.0.root)
			.finish_non_exhaustive()
	}
}

struct Shared {
	root: PathBuf,
	reader: Mutex<Option<Reader>>,
	retention: Mutex<Option<(Ledger, Deleter)>>,
	quarantine: Mutex<Option<Writer>>,
	closing: AtomicUsize,
	/// Why the process must end.
	failed: tokio::sync::watch::Sender<Option<String>>,
	gone: fn() -> bool,
	wait: Duration,
}

fn slot<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
	slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Close the connection in a slot and keep the slot locked, if its user lets
/// go of it in time.
fn close<T>(slot: &Mutex<Option<T>>, deadline: Instant) -> Option<MutexGuard<'_, Option<T>>> {
	loop {
		let mut guard = match slot.try_lock() {
			Ok(guard) => guard,
			Err(TryLockError::Poisoned(guard)) => guard.into_inner(),
			Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
				std::thread::sleep(Duration::from_millis(5));
				continue;
			}
			Err(TryLockError::WouldBlock) => return None,
		};
		*guard = None;
		return Some(guard);
	}
}

impl Connections {
	/// Prepares the connections to the queue of a spool. They open when they are first used.
	#[must_use]
	pub fn new(root: &Path) -> Self {
		executable::remember();
		Self::with(root, CLOSE_WAIT, executable::is_gone)
	}

	fn with(root: &Path, wait: Duration, gone: fn() -> bool) -> Self {
		Self(Arc::new(Shared {
			root: root.to_owned(),
			reader: Mutex::default(),
			retention: Mutex::default(),
			quarantine: Mutex::default(),
			closing: AtomicUsize::new(0),
			failed: tokio::sync::watch::Sender::new(None),
			gone,
			wait,
		}))
	}

	/// The directory of the spool.
	#[must_use]
	pub fn root(&self) -> &Path {
		&self.0.root
	}

	/// Read from the queue. The reader stays open for the next call.
	///
	/// After an error all connections are closed, and the next use opens them again.
	///
	/// # Errors
	/// Returns an error if the queue cannot be opened or `read` fails.
	pub fn read<T>(&self, read: impl FnOnce(&Reader) -> Result<T>) -> Result<T> {
		self.using(&self.0.reader, Reader::open, |reader| {
			read(reader).map_err(|error| match reader {
				Reader::Sqlite(db) => spool::name_refusal(db, error),
				Reader::Legacy(_) => error,
			})
		})
	}

	pub(crate) fn quarantine<T>(&self, write: impl FnOnce(&mut Writer) -> Result<T>) -> Result<T> {
		let mut stuck = false;
		let value = self.using(&self.0.quarantine, Writer::open, |writer| {
			let result = write(writer);
			stuck = writer.stuck();
			result
		})?;
		if stuck {
			self.release()?;
		}
		Ok(value)
	}

	/// The retention thread's connections. It calls [`Self::release`] itself
	/// after an error, once it has let go of the slot.
	pub(crate) fn retention(&self) -> MutexGuard<'_, Option<(Ledger, Deleter)>> {
		slot(&self.0.retention)
	}

	fn using<C, T>(
		&self,
		connection: &Mutex<Option<C>>,
		open: impl FnOnce(&Path) -> Result<C>,
		work: impl FnOnce(&mut C) -> Result<T>,
	) -> Result<T> {
		let result = (|| {
			let mut guard = slot(connection);
			let mut connection = match guard.take() {
				Some(connection) => connection,
				None => open(&self.0.root)?,
			};
			let value = work(&mut connection)?;
			*guard = Some(connection);
			Ok(value)
		})();
		if result.is_err() {
			self.release()?;
		}
		result.map_err(|error| spool::name_lock_refusal(&self.0.root, error))
	}

	/// End the worker if `error` is a refusal that only a restart can end. For
	/// the retention thread, which otherwise repeats a failed pass forever.
	pub(crate) fn end_if_refused_for_good(&self, error: &anyhow::Error) {
		if is_refusal(error) && (self.0.gone)() {
			let gone = ExecutableGone::new("spool retention", error);
			self.0.failed.send_replace(Some(gone.to_string()));
		}
	}

	/// Another user waits for this one to let go of its connection.
	pub(crate) fn closing(&self) -> bool {
		self.0.closing.load(Relaxed) > 0
	}

	/// Close every connection at once, which releases all locks of this process
	/// on the queue. The caller must not be using any of them.
	///
	/// # Errors
	/// Returns an error if a lock remains. Only the end of the process can
	/// release it then, and [`Self::watch`] completes.
	pub fn release(&self) -> Result<()> {
		let shared = &*self.0;
		let deadline = Instant::now() + shared.wait;
		shared.closing.fetch_add(1, Relaxed);
		let closed = (
			close(&shared.reader, deadline),
			close(&shared.retention, deadline),
			close(&shared.quarantine, deadline),
		);
		shared.closing.fetch_sub(1, Relaxed);
		let locks = if matches!(closed, (Some(_), Some(_), Some(_))) {
			locks::ALL
		} else {
			// A long checkpoint may still run, and does not block capture.
			locks::WRITE
		};
		let held = self.leaked(locks);
		drop(closed);
		// While the system refuses to tell, the next check decides.
		if held.unwrap_or(false) {
			shared.failed.send_replace(Some(STUCK.into()));
			return Err(anyhow!(STUCK));
		}
		Ok(())
	}

	fn leaked(&self, locks: &[u8]) -> Result<bool> {
		let path = locks::path(&self.0.root);
		if !path.try_exists()? {
			return Ok(false);
		}
		let index = locks::open(&path)?;
		if !index.held(locks)? {
			return Ok(false);
		}
		let _writing = index.writing();
		Ok(index.leaked(locks)?)
	}

	/// Look for a lock left by an operation that reported no error, and release
	/// it.
	fn check(&self) -> Result<()> {
		if self.leaked(locks::WRITE).unwrap_or(false) {
			eprintln!("warning: {Leaked}; closing the queue and opening it again");
			self.release()?;
		}
		Ok(())
	}

	/// Checks once a second for a lock that was left behind, and completes when the process must
	/// exit.
	///
	/// That is the case if a lock cannot be released, or if the system refuses access to the files
	/// and only a restart can help. The returned error says why. The process should then exit
	/// without waiting for its other threads.
	///
	/// Run it on the same task as the calls of [`Self::read`], for example with `tokio::select!`, so
	/// that the two never overlap.
	pub async fn watch(&self) -> anyhow::Error {
		let mut failed = self.0.failed.subscribe();
		loop {
			tokio::select! {
				biased;
				// The sender lives as long as `self`.
				Ok(reason) = failed.wait_for(Option::is_some) => {
					return anyhow!(reason.clone().unwrap_or_default());
				}
				() = tokio::time::sleep(CHECK_INTERVAL) => {}
			}
			if let Err(error) = self.check() {
				return error;
			}
		}
	}

	/// Whether [`Self::watch`] ends the process.
	pub(crate) fn has_failed(&self) -> bool {
		self.0.failed.borrow().is_some()
	}
}

const STUCK: &str = "this process holds a lock on the queue that it cannot release; it exits so that capture can write again";

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		Quarantine,
		locks::tests::{Other, refuse_unlocks},
		outcomes::{Classification, tests::entry},
		retention::{Policy, Retention},
		spool::{self, Limits, Queue, Record},
		storage,
	};
	use serde_json::json;
	use std::time::SystemTime;

	const DAY: u64 = 86_400;

	/// A spool with ten old, handled messages and a worker's connections.
	fn worker() -> Result<(tempfile::TempDir, Connections, Retention, Quarantine)> {
		let d = tempfile::tempdir()?;
		let root = d.path();
		spool::initialize(root)?;
		let mut queue = Queue::open(root, Limits::quota(u64::MAX))?;
		let old = SystemTime::now() - Duration::from_secs(2 * DAY);
		let records = (1..=10)
			.map(|n| Record::encode(&json!({"n": n}), old))
			.collect::<Result<Vec<_>>>()?;
		queue.push_batch(&records)?;
		let mut entries = Vec::new();
		for (sequence, record) in (1..).zip(&records) {
			let mut entry = entry(sequence, Classification::Applied);
			entry.checksum = *record.checksum();
			entries.push(entry);
		}
		Ledger::open(root)?.commit(&entries)?;
		storage::atomic(&root.join("ack.json"), &10)?;
		let connections = Connections::with(root, Duration::from_millis(500), || true);
		connections.read(Reader::latest)?;
		let policy = Policy {
			age_seconds: DAY,
			quota_bytes: 1_000_000,
		};
		let retention = Retention::sharing(&connections, policy);
		let quarantine = Quarantine::sharing(&connections);
		Ok((d, connections, retention, quarantine))
	}

	fn insert(capture: &mut Other) -> Result<()> {
		capture.insert().map_err(anyhow::Error::msg)
	}

	#[test]
	fn capture_can_write_after_any_write_of_the_worker() -> Result<()> {
		let (d, connections, mut retention, mut quarantine) = worker()?;
		let mut capture = Other::start(d.path());
		let store = |quarantine: &mut Quarantine| quarantine.store(1, b"raw", &json!({}));

		assert!(store(&mut quarantine)?);
		connections.quarantine(|writer| {
			refuse_unlocks(&writer.db, 1);
			Ok(())
		})?;
		let error = store(&mut quarantine).unwrap_err();
		assert!(error.is::<Leaked>() && crate::retry::is_transient(&error));
		insert(&mut capture)?;
		assert!(store(&mut quarantine)?);

		// A pass that is told to stop opens its connections and deletes nothing.
		assert_eq!(retention.pass(&|| true)?.deleted, 0);
		let guard = connections.retention();
		refuse_unlocks(&guard.as_ref().unwrap().1.writer.db, 1);
		drop(guard);
		let error = retention.pass(&|| false).unwrap_err();
		assert!(error.is::<Leaked>());
		insert(&mut capture)?;
		retention.pass(&|| false)?;
		assert_eq!(connections.read(Reader::oldest)?.unwrap().sequence, 11);
		Ok(())
	}

	#[tokio::test]
	async fn a_lock_left_without_an_error_is_found_within_seconds() -> Result<()> {
		let (d, connections, _, mut quarantine) = worker()?;
		let mut capture = Other::start(d.path());
		assert!(quarantine.store(1, b"raw", &json!({}))?);
		connections.quarantine(|writer| {
			refuse_unlocks(&writer.db, 1);
			Ok(writer.db.execute_batch("BEGIN IMMEDIATE; ROLLBACK")?)
		})?;
		assert!(capture.insert().unwrap_err().contains("locked"));
		let watched = tokio::time::timeout(CHECK_INTERVAL * 2, connections.watch()).await;
		watched.unwrap_err();
		insert(&mut capture)
	}

	#[test]
	fn a_write_lock_that_stays_taken_reopens_the_connections() -> Result<()> {
		let (d, connections, mut retention, mut quarantine) = worker()?;
		std::fs::write(d.path().join("listener.json"), b"{}")?;
		let open = || connections.0.reader.lock().unwrap().is_some();
		assert!(open());
		let mut capture = Other::start(d.path());
		capture.begin();
		assert!(!quarantine.store(1, b"raw", &json!({}))?);
		assert!(!open());

		connections.read(Reader::latest)?;
		assert_eq!(retention.pass(&|| false)?.deleted, 0);
		assert!(!open() && connections.retention().is_none());
		capture.rollback();
		assert!(quarantine.store(1, b"raw", &json!({}))?);
		assert_eq!(retention.pass(&|| false)?.deleted, 10);
		Ok(())
	}

	#[tokio::test]
	async fn a_lock_that_cannot_be_released_ends_the_worker() -> Result<()> {
		let (_d, connections, _, mut quarantine) = worker()?;
		assert!(quarantine.store(1, b"raw", &json!({}))?);
		// A read that never ends keeps the lock alive.
		let (reading, started) = std::sync::mpsc::channel();
		let (finish, finished) = std::sync::mpsc::channel::<()>();
		let reader = connections.clone();
		let thread = std::thread::spawn(move || {
			reader.read(|_| {
				reading.send(())?;
				let _ = finished.recv();
				Ok(())
			})
		});
		started.recv()?;
		connections.quarantine(|writer| {
			refuse_unlocks(&writer.db, 1);
			Ok(())
		})?;
		let error = quarantine.store(1, b"raw", &json!({})).unwrap_err();
		assert!(!crate::retry::is_transient(&error));
		let failed = tokio::time::timeout(Duration::from_secs(1), connections.watch()).await?;
		assert_eq!(format!("{failed:#}"), format!("{error:#}"));
		drop(finish);
		thread.join().unwrap()?;
		Ok(())
	}

	#[cfg(unix)]
	#[test]
	fn a_running_checkpoint_is_not_a_lock_that_cannot_be_released() -> Result<()> {
		use std::os::fd::AsRawFd;
		let (d, connections, _, _) = worker()?;
		let file = std::fs::File::options()
			.read(true)
			.write(true)
			.open(locks::path(d.path()))?;
		// SAFETY: all fields are integers, for which zero is valid. Zero is also
		// `SEEK_SET`.
		let mut lock: libc::flock = unsafe { std::mem::zeroed() };
		lock.l_type = locks::kind::WRITE;
		(lock.l_start, lock.l_len) = (locks::CHECKPOINT[0].into(), 1);
		// SAFETY: the descriptor is open and `lock` outlives the call.
		let locked = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &raw const lock) };
		assert_eq!(locked, 0, "{}", std::io::Error::last_os_error());
		// The retention thread is busy, so the lock may be in use.
		let retention = connections.retention();
		connections.release()?;
		assert!(!connections.has_failed());
		drop(retention);
		Ok(())
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn a_refused_retention_pass_ends_a_worker_without_an_executable() -> Result<()> {
		use std::{fs::Permissions, os::unix::fs::PermissionsExt};
		let (d, connections, mut retention, _) = worker()?;
		let file = d.path().join("queue.sqlite");
		std::fs::set_permissions(&file, Permissions::from_mode(0o000))?;
		if std::fs::File::open(&file).is_ok() {
			// The superuser is not refused.
			return Ok(());
		}
		// SQLite reuses open files while it has any.
		connections.release()?;
		let error = retention.pass(&|| false).unwrap_err();
		assert!(is_refusal(&error), "{error:#}");
		let end = tokio::time::timeout(Duration::from_secs(1), connections.watch()).await?;
		let text = format!("{end:#}");
		assert!(text.contains("running executable was removed"), "{text}");
		assert!(!text.contains(&d.path().display().to_string()), "{text}");

		let present = Connections::with(d.path(), Duration::ZERO, || false);
		present.end_if_refused_for_good(&error);
		assert!(!present.has_failed());
		std::fs::set_permissions(&file, Permissions::from_mode(0o600))?;
		Ok(())
	}

	#[test]
	fn a_release_interrupts_a_running_pass() -> Result<()> {
		let (_d, connections, _, _) = worker()?;
		let user = connections.clone();
		let thread = std::thread::spawn(move || {
			let slot = user.retention();
			while !user.closing() {
				std::thread::sleep(Duration::from_millis(1));
			}
			drop(slot);
		});
		while connections.0.retention.try_lock().is_ok() && !thread.is_finished() {
			std::thread::yield_now();
		}
		connections.release()?;
		thread.join().unwrap();
		Ok(())
	}
}
