use super::{Doubt, Limits, Queue};
use crate::{
	locks::tests::{Other, refuse_unlocks},
	retry::{self, Gate, QuotaReached, Step},
	spool::{Reader, Record, confirm, counters, initialize},
};
use anyhow::Result;
use rusqlite::{Connection, ffi};
use serde_json::json;
use std::{
	ffi::c_int,
	path::Path,
	sync::{
		OnceLock,
		atomic::{AtomicBool, Ordering::Relaxed},
	},
	time::{Duration, UNIX_EPOCH},
};

#[test]
fn retained_pages_skip_deleted_sequences_and_stay_in_range() -> Result<()> {
	let dir = tempfile::tempdir()?;
	initialize(dir.path())?;
	let mut queue = Queue::open(dir.path(), Limits::quota(1_000_000))?;
	for n in 1..=6 {
		queue.push(&json!({ "n": n }))?;
	}
	queue
		.db()?
		.execute("DELETE FROM messages WHERE sequence IN (1, 3)", [])?;
	let reader = Reader::open(dir.path())?;
	let page = |from, limit| -> Result<Vec<u64>> {
		Ok(reader
			.page(from..=5, limit, usize::MAX)?
			.into_iter()
			.map(|message| message.sequence)
			.collect())
	};
	assert_eq!(page(1, 2)?, [2, 4]);
	assert_eq!(page(5, 2)?, [5]);
	assert_eq!(page(6, 2)?, Vec::<u64>::new());
	Ok(())
}

#[test]
fn rejected_batch_leaves_sequence_and_quota_unchanged() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	initialize(root)?;
	let records = [
		Record::encode(&json!({"n": 1}), UNIX_EPOCH)?,
		Record::encode(&json!({"n": 2}), UNIX_EPOCH)?,
	];
	let mut queue = Queue::open(root, Limits::quota(records[0].payload_len() as u64))?;
	let reader = Reader::open(root)?;
	queue.push_batch(&records).unwrap_err();
	assert_eq!(reader.latest()?, 0);
	assert_eq!(queue.push_batch(&records[..1])?, 1);
	assert_eq!(reader.raw(1)?, b"{\"n\":1}\n");
	Ok(())
}

fn batch(numbers: std::ops::RangeInclusive<u64>) -> Result<Vec<Record>> {
	numbers
		.map(|n| Record::encode(&json!({"n": n}), UNIX_EPOCH))
		.collect()
}

/// A queue whose commit took effect but reported an error.
fn doubtful(root: &Path, records: &[Record]) -> Result<Queue> {
	initialize(root)?;
	let failed = AtomicBool::new(false);
	let gate = Gate::new(move |step| {
		let first = step == Step::Committed && !failed.swap(true, Relaxed);
		if first {
			return Err(std::io::ErrorKind::TimedOut.into());
		}
		Ok(())
	});
	let mut queue = Queue::open(root, Limits::quota(1_000_000))?
		.with_faults(gate, Duration::from_millis(50))?;
	let error = queue.push_batch(records).unwrap_err();
	assert!(retry::is_transient(&error), "{error:#}");
	Ok(queue)
}

#[test]
fn a_commit_of_unknown_result_is_settled_before_the_next_write() -> Result<()> {
	// Offered again: found, not inserted twice.
	let dir = tempfile::tempdir()?;
	let records = batch(1..=3)?;
	let mut queue = doubtful(dir.path(), &records)?;
	assert_eq!(queue.push_batch(&records)?, 1);
	assert_eq!(queue.push_batch(&batch(4..=5)?)?, 4);
	assert_eq!(Reader::open(dir.path())?.latest()?, 5);

	// A different batch follows the settled one.
	let dir = tempfile::tempdir()?;
	let mut queue = doubtful(dir.path(), &records)?;
	assert_eq!(queue.push_batch(&batch(4..=5)?)?, 4);
	assert_eq!(Reader::open(dir.path())?.latest()?, 5);

	// Retention may delete settled messages at any time.
	for delete in ["sequence = 1", "sequence <= 3"] {
		let dir = tempfile::tempdir()?;
		let mut queue = doubtful(dir.path(), &records)?;
		let Reader::Sqlite(db) = Reader::open(dir.path())? else {
			unreachable!()
		};
		db.execute(&format!("DELETE FROM messages WHERE {delete}"), [])?;
		assert_eq!(queue.push_batch(&records)?, 1);
		assert_eq!(queue.push_batch(&batch(4..=4)?)?, 4);
	}

	// Anything else in those sequences is not this queue's work.
	for change in [
		"UPDATE messages SET sha256 = zeroblob(32) WHERE sequence = 2",
		"UPDATE queue_meta SET next_sequence = 9",
	] {
		let dir = tempfile::tempdir()?;
		let mut queue = doubtful(dir.path(), &records)?;
		let Reader::Sqlite(db) = Reader::open(dir.path())? else {
			unreachable!()
		};
		db.execute(change, [])?;
		let error = queue.push_batch(&records).unwrap_err();
		assert!(format!("{error:#}").contains("queue changed"), "{error:#}");
		assert!(!retry::is_transient(&error));
	}
	Ok(())
}

type Sync = unsafe extern "C" fn(*mut ffi::sqlite3_file, c_int) -> c_int;
static SYNC: OnceLock<Sync> = OnceLock::new();
static SYNC_REFUSED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn sync(file: *mut ffi::sqlite3_file, flags: c_int) -> c_int {
	if SYNC_REFUSED.swap(false, Relaxed) {
		return ffi::SQLITE_IOERR_FSYNC;
	}
	// SAFETY: these are the arguments SQLite passed for this file.
	unsafe { SYNC.get().unwrap()(file, flags) }
}

/// Refuse the next sync of the WAL of `db`.
fn refuse_wal_sync(db: &Connection) {
	let mut file: *mut ffi::sqlite3_file = std::ptr::null_mut();
	// SAFETY: the connection is open, and SQLite stores its WAL's file
	// pointer. The replaced method table is leaked, so it outlives the file.
	unsafe {
		let code = ffi::sqlite3_file_control(
			db.handle(),
			c"main".as_ptr(),
			ffi::SQLITE_FCNTL_JOURNAL_POINTER,
			(&raw mut file).cast(),
		);
		assert_eq!(code, ffi::SQLITE_OK);
		let mut methods = std::ptr::read((*file).pMethods);
		SYNC.get_or_init(|| methods.xSync.unwrap());
		methods.xSync = Some(sync);
		(*file).pMethods = Box::leak(Box::new(methods));
	}
	SYNC_REFUSED.store(true, Relaxed);
}

#[test]
fn a_failed_commit_that_returns_with_the_wal_is_not_repeated() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path();
	initialize(root)?;
	let mut queue = Queue::open(root, Limits::quota(1_000_000))?
		.with_faults(Gate::default(), Duration::from_millis(50))?;
	queue.push_batch(&batch(1..=2)?)?;
	// A worker that has the queue open keeps the WAL from being recovered.
	let mut worker = Other::start(root);
	worker.begin();
	worker.rollback();
	let records = batch(3..=5)?;
	// The frames of this commit reach the WAL, but not its index.
	refuse_wal_sync(queue.db()?);
	queue.push_batch(&records).unwrap_err();
	assert!(!SYNC_REFUSED.load(Relaxed));
	// The queue does not show the commit yet, and cannot repeat it now.
	worker.begin();
	let error = format!("{:#}", queue.push_batch(&records).unwrap_err());
	assert!(error.contains("database is locked"), "{error}");
	// Without the worker, the next connection recovers the WAL.
	drop(worker);
	assert_eq!(queue.push_batch(&records)?, 3);
	assert_eq!(queue.push_batch(&batch(6..=6)?)?, 6);
	assert_eq!(Reader::open(root)?.latest()?, 6);
	Ok(())
}

#[test]
fn a_lock_sqlite_failed_to_release_ends_with_the_write() -> Result<()> {
	let d = tempfile::tempdir()?;
	let root = d.path();
	initialize(root)?;
	let mut queue = Queue::open(root, Limits::quota(100))?;
	let mut other = Other::start(root);
	let mut worker_can_write = || {
		other.begin();
		other.rollback();
	};
	// A commit.
	refuse_unlocks(queue.db()?, 1);
	assert_eq!(queue.push(&json!(1))?, 1);
	worker_can_write();
	assert_eq!(queue.push(&json!(2))?, 2);
	// A rollback at the quota.
	refuse_unlocks(queue.db()?, 1);
	queue.usage.quota = 4;
	let error = queue.push(&json!(3)).unwrap_err();
	assert!(error.is::<QuotaReached>());
	worker_can_write();
	queue.usage.quota = 6;
	assert_eq!(queue.push(&json!(3))?, 3);
	Ok(())
}

#[test]
fn capture_recovers_once_no_other_connection_keeps_a_lock_alive() -> Result<()> {
	let d = tempfile::tempdir()?;
	let root = d.path();
	initialize(root)?;
	let mut queue = Queue::open(root, Limits::quota(100))?
		.with_faults(Gate::default(), Duration::from_millis(50))?;
	queue.push(&json!(1))?;
	let reader = Reader::open(root)?;
	reader.latest()?;
	refuse_unlocks(queue.db()?, 1);
	assert_eq!(queue.push(&json!(2))?, 2);
	let error = queue.push(&json!(3)).unwrap_err();
	assert!(format!("{error:#}").contains("database is locked"));
	assert!(retry::is_transient(&error));
	drop(reader);
	assert_eq!(queue.push(&json!(3))?, 3);
	Ok(())
}

/// The batch is written again if its result is settled but not returned.
#[test]
fn a_failure_after_confirming_a_commit_leaves_it_in_doubt() -> Result<()> {
	let dir = tempfile::tempdir()?;
	initialize(dir.path())?;
	let records = batch(1..=3)?;
	let mut queue = Queue::open(dir.path(), Limits::quota(1_000_000))?;
	queue.push_batch(&records)?;
	queue.doubt = Some(Doubt {
		first: 1,
		checksums: records.iter().map(|record| *record.checksum()).collect(),
	});
	let db = Connection::open(dir.path().join("queue.sqlite"))?;
	let bytes = counters(&db)?.1;
	// Only the read of the counters fails.
	db.execute("UPDATE queue_meta SET logical_bytes = 'unreadable'", [])?;
	queue.settle(&db, &records).unwrap_err();
	assert!(queue.doubt.is_some());
	db.execute("UPDATE queue_meta SET logical_bytes = ?1", [bytes])?;
	assert_eq!(queue.settle(&db, &records)?, Some(1));
	assert!(queue.doubt.is_none());
	Ok(())
}

#[test]
fn confirming_a_commit_always_writes_and_syncs_the_wal() -> Result<()> {
	let dir = tempfile::tempdir()?;
	initialize(dir.path())?;
	let mut queue = Queue::open(dir.path(), Limits::quota(1_000_000))?;
	queue.push_batch(&batch(1..=1)?)?;
	let wal = || Ok::<_, anyhow::Error>(dir.path().join("queue.sqlite-wal").metadata()?.len());
	for _ in 0..3 {
		let before = wal()?;
		confirm(queue.db()?)?;
		assert!(wal()? > before);
	}
	assert_eq!(Reader::open(dir.path())?.latest()?, 1);
	Ok(())
}
