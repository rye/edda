//! Opening the databases with the durability the spool needs, and naming the
//! errors that mean the system refused access.
use crate::{locks, retry::Refused};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, ErrorCode, OpenFlags, ffi};
use std::{fs, path::Path, time::Duration};

const APPLICATION_ID: i64 = 1_162_105_138;
/// How long other users of these databases wait for a lock.
pub(crate) const LOCK_WAIT: Duration = Duration::from_secs(30);

/// Open a spool-side database with the spool's durability and symlink rules.
pub(crate) fn database(
	path: &Path,
	create: bool,
	label: &str,
	lock_wait: Duration,
) -> Result<Connection> {
	if path.try_exists()? {
		ensure!(
			!fs::symlink_metadata(path)?.file_type().is_symlink(),
			"{label} must not be a symlink"
		);
	}
	let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE
		| OpenFlags::SQLITE_OPEN_NO_MUTEX
		| OpenFlags::SQLITE_OPEN_NOFOLLOW;
	if create {
		flags |= OpenFlags::SQLITE_OPEN_CREATE;
	}
	// macOS /var is itself a symlink. Resolve trusted parents while keeping
	// NOFOLLOW protection for the database file itself.
	let path = fs::canonicalize(path.parent().context("database parent missing")?)?
		.join(path.file_name().context("database filename missing")?);
	let db = match Connection::open_with_flags(&path, flags) {
		Ok(db) => db,
		Err(error) => {
			let error = anyhow::Error::from(error);
			let refused = if extended_code(&error) == Some(ffi::SQLITE_IOERR_ACCESS) {
				path.to_str().is_some_and(lookup_refused)
			} else {
				open_refused(&path, flags)
			};
			return Err(if refused {
				error.context(Refused)
			} else {
				error
			});
		}
	};
	db.busy_timeout(lock_wait)?;
	let configured = db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA fullfsync=ON; PRAGMA checkpoint_fullfsync=ON; PRAGMA wal_autocheckpoint=1000;");
	configured.map_err(|error| name_refusal(&db, error.into()))?;
	Ok(db)
}

fn is_refused(errno: i32) -> bool {
	std::io::Error::from_raw_os_error(errno).kind() == std::io::ErrorKind::PermissionDenied
}

/// Whether the system refuses to open a database. `rusqlite` drops the cause
/// together with the failed connection, so this opens it once more. Only SQLite
/// may do that: closing another descriptor would drop this process's locks.
fn open_refused(path: &Path, flags: OpenFlags) -> bool {
	let Ok(path) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
		return false;
	};
	let mut db = std::ptr::null_mut();
	// SAFETY: the path is a C string, and the handle is closed even after an
	// error, as SQLite requires.
	unsafe {
		let code = ffi::sqlite3_open_v2(path.as_ptr(), &raw mut db, flags.bits(), std::ptr::null());
		let errno = ffi::sqlite3_system_errno(db);
		ffi::sqlite3_close(db);
		code & 0xff == ffi::SQLITE_CANTOPEN && is_refused(errno)
	}
}

/// Whether the system refuses to look for a database or its WAL. Apple's SQLite
/// reports such a failure, but not its cause.
fn lookup_refused(path: &str) -> bool {
	[path.into(), format!("{path}-wal")].iter().any(|path| {
		fs::symlink_metadata(path)
			.is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
	})
}

fn extended_code(error: &anyhow::Error) -> Option<i32> {
	let error = error.downcast_ref::<rusqlite::Error>()?.sqlite_error()?;
	Some(error.extended_code)
}

/// Say so if the system refused permission for the operation that just failed
/// on `db`.
pub(crate) fn name_refusal(db: &Connection, error: anyhow::Error) -> anyhow::Error {
	let code = error
		.downcast_ref::<rusqlite::Error>()
		.and_then(rusqlite::Error::sqlite_error_code);
	// SQLite records the cause for these two results only.
	if !matches!(
		code,
		Some(ErrorCode::CannotOpen | ErrorCode::SystemIoFailure)
	) {
		return error;
	}
	let refused = if extended_code(&error) == Some(ffi::SQLITE_IOERR_ACCESS) {
		db.path().is_some_and(lookup_refused)
	} else {
		// SAFETY: the connection is open.
		is_refused(unsafe { ffi::sqlite3_system_errno(db.handle()) })
	};
	if refused {
		error.context(Refused)
	} else {
		error
	}
}

/// Replace a result that blames another process for a lock if the system does
/// not let this process use locks.
pub(crate) fn name_lock_refusal(root: &Path, error: anyhow::Error) -> anyhow::Error {
	let code = error
		.downcast_ref::<rusqlite::Error>()
		.and_then(rusqlite::Error::sqlite_error_code);
	if !matches!(
		code,
		Some(
			ErrorCode::DatabaseBusy
				| ErrorCode::DatabaseLocked
				| ErrorCode::FileLockingProtocolFailed
		)
	) {
		return error;
	}
	match locks::open(&locks::path(root)).map(|index| index.refusal()) {
		Ok(Some(refusal)) => anyhow::Error::from(refusal).context("lock the queue"),
		_ => error,
	}
}

pub(crate) fn connection(path: &Path, create: bool) -> Result<Connection> {
	connection_waiting(path, create, LOCK_WAIT)
}

pub(super) fn connection_waiting(
	path: &Path,
	create: bool,
	lock_wait: Duration,
) -> Result<Connection> {
	let db = database(path, create, "queue database", lock_wait)?;
	if !create {
		let app: i64 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
		let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
		ensure!(
			app == APPLICATION_ID && version == 2,
			"unknown queue database format"
		);
	}
	Ok(db)
}

/// Commit a page unconditionally, which syncs the WAL. Everything this
/// connection can see is durable afterwards, including a commit whose own
/// sync reported an error.
pub(crate) fn confirm(db: &Connection) -> Result<()> {
	let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
	// SQLite skips page writes for updates that change nothing, but not here.
	Ok(db.pragma_update(None, "user_version", version)?)
}
