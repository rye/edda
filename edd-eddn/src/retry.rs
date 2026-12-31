//! Which storage failures pass on their own, and how long to wait for that.
//!
//! Another process can hold a lock, the spool can be full until retention runs,
//! and a file operation can be interrupted, time out or hit a busy device. A
//! refused permission may pass too, for example on a network volume or after
//! someone corrects it. It does not pass if the program file of this process was
//! removed or replaced, see [`ExecutableGone`].
//!
//! The functions of this crate do not repeat a failed operation unless their page
//! says so. The caller decides, because it can be unknown whether the operation
//! took effect, and not everything is safe to do twice. [`Outage`] helps with the
//! waiting.
use crate::{executable, locks::Leaked};
use anyhow::{Error, Result};
use chrono::{DateTime, Utc};
use rusqlite::ErrorCode;
use std::{
	io::ErrorKind,
	time::{Duration, Instant},
};

/// How long one run of failures may last before the caller gives up.
pub const DEFAULT_PATIENCE_SECONDS: u64 = 300;
/// The longest configurable wait.
pub const MAX_PATIENCE_SECONDS: u64 = 86_400;
const FIRST_DELAY: Duration = Duration::from_millis(50);
const MAX_DELAY: Duration = Duration::from_secs(2);
const LOG_INTERVAL: Duration = Duration::from_secs(30);
const TEXT_BYTES: usize = 240;
/// SQLite gives up on a lock with "locking protocol". Supervisors look for the
/// other words.
const LOCKING_PROTOCOL: &str = "database is locked (locking protocol)";
/// Once the executable is gone, how often and how long a refused operation is
/// still repeated, to store what is already received.
const LAST_ATTEMPTS: u32 = 3;
const LAST_PATIENCE: Duration = Duration::from_secs(10);

/// The error when the next messages do not fit into the quota of the queue.
///
/// [Retention](crate::retention) can free space, so this can pass without a restart.
#[derive(Debug)]
pub struct QuotaReached {
	/// How many bytes the messages in the queue take now. This can be less than the quota.
	pub used: u64,
	/// How many they can take.
	pub quota: u64,
}

impl std::fmt::Display for QuotaReached {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(
			f,
			"LOSS RISK: queue quota reached: {} of {} bytes used",
			self.used, self.quota
		)
	}
}

impl std::error::Error for QuotaReached {}

/// The system refused a file operation inside SQLite, whose own result does not
/// say so.
#[derive(Debug)]
pub(crate) struct Refused;

impl std::fmt::Display for Refused {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("the system refused a file operation")
	}
}

impl std::error::Error for Refused {}

/// The system refuses file operations, and the file this process runs from is
/// gone. Only a restart helps. The text names no path.
#[derive(Debug)]
pub struct ExecutableGone {
	cause: String,
}

impl ExecutableGone {
	pub(crate) fn new(what: &str, error: &Error) -> Self {
		Self {
			cause: describe(what, error),
		}
	}
}

impl std::fmt::Display for ExecutableGone {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(
			f,
			"the running executable was removed or replaced, so the system may refuse file access until this process is restarted ({})",
			self.cause
		)
	}
}

impl std::error::Error for ExecutableGone {}

/// Whether the system refused permission for a file operation. SQLite opens a
/// file read-only when it may not write to it, and Apple's SQLite reports a
/// refused `open` as a missing authorization. No connection here installs an
/// authorizer, which is the only other source of that code.
pub(crate) fn is_refusal(error: &Error) -> bool {
	// A context is not among the causes that `chain` can tell apart.
	error.is::<Refused>()
		|| error.chain().any(|cause| {
			cause.is::<Leaked>()
				|| cause
					.downcast_ref::<std::io::Error>()
					.is_some_and(|error| error.kind() == ErrorKind::PermissionDenied)
				|| cause
					.downcast_ref::<serde_json::Error>()
					.and_then(serde_json::Error::io_error_kind)
					.is_some_and(|kind| kind == ErrorKind::PermissionDenied)
				|| cause
					.downcast_ref::<rusqlite::Error>()
					.and_then(rusqlite::Error::sqlite_error_code)
					.is_some_and(|code| {
						matches!(
							code,
							ErrorCode::PermissionDenied
								| ErrorCode::ReadOnly
								| ErrorCode::AuthorizationForStatementDenied
						)
					})
		})
}

fn io_passes(error: &std::io::Error) -> bool {
	#[cfg(unix)]
	if let Some(code) = error.raw_os_error() {
		// EAGAIN and EWOULDBLOCK are one value on some systems.
		return matches!(
			code,
			libc::EPERM
				| libc::EACCES
				| libc::EINTR
				| libc::EAGAIN
				| libc::EBUSY
				| libc::ETIMEDOUT
				| libc::EIO
		) || code == libc::EWOULDBLOCK;
	}
	kind_passes(error.kind())
}

fn kind_passes(kind: ErrorKind) -> bool {
	matches!(
		kind,
		ErrorKind::PermissionDenied
			| ErrorKind::Interrupted
			| ErrorKind::WouldBlock
			| ErrorKind::ResourceBusy
			| ErrorKind::TimedOut
	)
}

// Extended result codes that the minimum supported SQLite headers lack.
const CANTOPEN_SYMLINK: i32 = rusqlite::ffi::SQLITE_CANTOPEN | (6 << 8);
const IOERR_DATA: i32 = rusqlite::ffi::SQLITE_IOERR | (32 << 8);
const IOERR_CORRUPTFS: i32 = rusqlite::ffi::SQLITE_IOERR | (33 << 8);

fn sqlite_passes(error: rusqlite::ffi::Error) -> bool {
	use rusqlite::ffi;
	match error.extended_code {
		// The filesystem or the page checksums are damaged, or the path is not
		// a database file.
		IOERR_CORRUPTFS | IOERR_DATA | ffi::SQLITE_CANTOPEN_ISDIR | CANTOPEN_SYMLINK => false,
		// SQLite falls back to a read-only file when the system refuses to open
		// it for writing, and reports a database it may not inspect as moved.
		_ => matches!(
			error.code,
			ErrorCode::DatabaseBusy
				| ErrorCode::DatabaseLocked
				| ErrorCode::FileLockingProtocolFailed
				| ErrorCode::SystemIoFailure
				| ErrorCode::CannotOpen
				| ErrorCode::ReadOnly
				// SQLite's code for a lock refused with EPERM.
				| ErrorCode::PermissionDenied
				// Apple's code for a refused `open`.
				| ErrorCode::AuthorizationForStatementDenied
		),
	}
}

/// The first cause with a known verdict: whether it passes, and a text for it
/// that never contains a path.
fn verdict(error: &Error) -> Option<(bool, String)> {
	if error.is::<Refused>() {
		return Some((true, Refused.to_string()));
	}
	error.chain().find_map(|cause| {
		if let Some(quota) = cause.downcast_ref::<QuotaReached>() {
			return Some((true, quota.to_string()));
		}
		if cause.is::<Leaked>() {
			return Some((true, cause.to_string()));
		}
		if let Some(error) = cause.downcast_ref::<rusqlite::Error>() {
			return Some(match error.sqlite_error() {
				Some(error) => {
					let text = match error.code {
						// SQLite's own message, which supervisors look for.
						ErrorCode::DatabaseBusy => "database is locked".into(),
						ErrorCode::DatabaseLocked => "database table is locked".into(),
						ErrorCode::FileLockingProtocolFailed => LOCKING_PROTOCOL.into(),
						_ => error.to_string(),
					};
					(sqlite_passes(*error), text)
				}
				None => (false, "invalid SQLite data".into()),
			});
		}
		if let Some(error) = cause.downcast_ref::<std::io::Error>() {
			let text = if error.raw_os_error().is_some() {
				error.to_string()
			} else {
				error.kind().to_string()
			};
			return Some((io_passes(error), text));
		}
		let kind = cause.downcast_ref::<serde_json::Error>()?.io_error_kind()?;
		Some((kind_passes(kind), kind.to_string()))
	})
}

/// Whether a storage failure may pass while this process runs.
///
/// Examples are a lock of another process, a refused permission and a full queue. Damaged files,
/// unknown formats, a full disk and errors that are not about storage do not pass.
#[must_use]
pub fn is_transient(error: &Error) -> bool {
	verdict(error).is_some_and(|(passes, _)| passes)
}

/// Whether SQLite gave up waiting for a lock.
fn is_contention(error: &Error) -> bool {
	has_code(error, ErrorCode::DatabaseBusy)
}

fn has_code(error: &Error, code: ErrorCode) -> bool {
	error.chain().any(|cause| {
		cause
			.downcast_ref::<rusqlite::Error>()
			.and_then(rusqlite::Error::sqlite_error_code)
			.is_some_and(|found| found == code)
	})
}

/// A bounded description without local paths.
fn describe(what: &str, error: &Error) -> String {
	let cause = verdict(error).map_or_else(|| "unexpected error".into(), |(_, text)| text);
	let mut text = format!("{what}: {cause}");
	let mut end = text.len().min(TEXT_BYTES);
	while !text.is_char_boundary(end) {
		end -= 1;
	}
	text.truncate(end);
	text
}

/// Counts the failures of one part of the program that uses storage, and says how long to wait.
///
/// Call [`failed`](Self::failed) after each failure and [`recovered`](Self::recovered) after a
/// success, or let [`retry`](Self::retry) do both. The pauses start at 50 milliseconds and grow
/// to at most 2 seconds. It also writes to stderr that an outage has begun, that it goes on,
/// and that it has ended.
pub struct Outage {
	name: &'static str,
	patience: Duration,
	transient: fn(&Error) -> bool,
	since: Option<(Instant, DateTime<Utc>)>,
	attempts: u64,
	delay: Duration,
	retries: u64,
	last: Option<(String, DateTime<Utc>)>,
	logged: Option<Instant>,
	announced: bool,
	gone: fn() -> bool,
	last_attempts: Option<LastAttempts>,
}

impl std::fmt::Debug for Outage {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Outage")
			.field("name", &self.name)
			.field("attempts", &self.attempts)
			.field("retries", &self.retries)
			.field("since", &self.since)
			.finish_non_exhaustive()
	}
}

/// What is left to do once the executable is gone.
struct LastAttempts {
	since: Instant,
	made: u32,
	cause: String,
}

impl Outage {
	/// Starts without a failure. `name` is for messages, and `patience` is how long an outage can
	/// last before the caller gives up.
	#[must_use]
	pub fn new(name: &'static str, patience: Duration) -> Self {
		executable::remember();
		Self {
			name,
			patience,
			transient: is_transient,
			since: None,
			attempts: 0,
			delay: FIRST_DELAY,
			retries: 0,
			last: None,
			logged: None,
			announced: false,
			gone: executable::is_gone,
			last_attempts: None,
		}
	}

	/// Replace the search for this process's executable in a test.
	#[doc(hidden)]
	#[must_use]
	pub fn looking_for_executable(mut self, gone: fn() -> bool) -> Self {
		self.gone = gone;
		self
	}

	/// Decide with `transient` instead of [`is_transient`].
	#[must_use]
	pub fn classify(mut self, transient: fn(&Error) -> bool) -> Self {
		self.transient = transient;
		self
	}

	/// Remember a failure without starting an outage.
	pub(crate) fn note(&mut self, what: &str, error: &Error) {
		self.last = Some((describe(what, error), Utc::now()));
	}

	/// Counts a failed attempt, and returns the pause before the next one.
	///
	/// It is `None` if the failure will not pass or has lasted too long. A refusal after
	/// this process lost its executable gets only a few more attempts.
	pub fn failed(&mut self, what: &str, error: &Error) -> Option<Duration> {
		self.note(what, error);
		if !(self.transient)(error) {
			return None;
		}
		let now = Instant::now();
		let elapsed = now - self.since.get_or_insert_with(|| (now, Utc::now())).0;
		self.attempts += 1;
		let gone = is_refusal(error) && (self.last_attempts.is_some() || (self.gone)());
		if gone {
			self.count_last_attempt(what, error)?;
		}
		let left = self.patience.checked_sub(elapsed)?;
		if left.is_zero() {
			return None;
		}
		if !gone && self.logged.is_none_or(|at| at.elapsed() >= LOG_INTERVAL) {
			(self.logged, self.announced) = (Some(now), true);
			eprintln!(
				"warning: {}: {what} failed; retrying for up to {} more seconds: {error:#}",
				self.name,
				left.as_secs()
			);
		}
		self.retries += 1;
		let delay = if is_contention(error) {
			// SQLite has already waited for the lock.
			FIRST_DELAY
		} else {
			self.delay
		};
		self.delay = (self.delay * 2).min(MAX_DELAY);
		Some(delay.min(left))
	}

	fn count_last_attempt(&mut self, what: &str, error: &Error) -> Option<()> {
		let cause = describe(what, error);
		let name = self.name;
		let last = self.last_attempts.get_or_insert_with(|| {
			eprintln!("warning: {name}: the running executable was removed or replaced, so this process has to be restarted");
			LastAttempts {
				since: Instant::now(),
				made: 0,
				cause: String::new(),
			}
		});
		last.cause.clone_from(&cause);
		self.announced = true;
		if last.made >= LAST_ATTEMPTS || last.since.elapsed() >= LAST_PATIENCE {
			return None;
		}
		last.made += 1;
		eprintln!(
			"warning: {name}: {cause}; trying again before giving up, {} of {LAST_ATTEMPTS}",
			last.made
		);
		Some(())
	}

	/// Why this process must restart, once a refusal showed that its executable
	/// is gone. The work at hand may still have succeeded.
	#[must_use]
	pub fn executable_gone(&self) -> Option<ExecutableGone> {
		self.last_attempts.as_ref().map(|last| ExecutableGone {
			cause: last.cause.clone(),
		})
	}

	/// The error to return after [`Self::failed`] gave up.
	#[must_use]
	pub fn explain(&self, what: &str, error: Error) -> Error {
		if let Some(gone) = self.executable_gone()
			&& is_refusal(&error)
		{
			return gone.into();
		}
		match self.since {
			Some((since, _)) if (self.transient)(&error) => {
				let mut text = format!(
					"{what} kept failing for {:.1} seconds",
					since.elapsed().as_secs_f64()
				);
				if has_code(&error, ErrorCode::FileLockingProtocolFailed) {
					text = format!("{text}: {LOCKING_PROTOCOL}");
				}
				error.context(text)
			}
			_ => error,
		}
	}

	/// End the current outage, if any.
	pub fn recovered(&mut self) {
		let Some((since, _)) = self.since.take() else {
			return;
		};
		if self.announced {
			eprintln!(
				"{}: storage works again after {:.1} seconds and {} failed attempts",
				self.name,
				since.elapsed().as_secs_f64(),
				self.attempts
			);
		}
		self.announced = false;
		if let Some(last) = &mut self.last_attempts {
			last.made = 0;
		}
		self.attempts = 0;
		self.delay = FIRST_DELAY;
	}

	/// The unfinished outage, for an exit that has another cause.
	pub(crate) fn unfinished(&self) -> Option<String> {
		let (since, _) = self.since?;
		let (last, _) = self.last.as_ref()?;
		Some(format!(
			"storage was still failing after {:.1} seconds: {last}",
			since.elapsed().as_secs_f64()
		))
	}

	pub(crate) fn elapsed(&self) -> Duration {
		self.since.map_or(Duration::ZERO, |(at, _)| at.elapsed())
	}

	pub(crate) fn attempts(&self) -> u64 {
		self.attempts
	}

	/// Retries since the process started.
	pub(crate) fn retries(&self) -> u64 {
		self.retries
	}

	pub(crate) fn since(&self) -> Option<DateTime<Utc>> {
		self.since.map(|(_, at)| at)
	}

	pub(crate) fn last(&self) -> Option<&(String, DateTime<Utc>)> {
		self.last.as_ref()
	}

	/// Repeat `attempt` until it succeeds, fails for good, outlasts the
	/// patience, or `stop` completes during a pause.
	///
	/// # Errors
	/// Returns the last error of `attempt`.
	pub async fn retry<T>(
		&mut self,
		what: &str,
		stop: impl Future,
		mut attempt: impl AsyncFnMut() -> Result<T>,
	) -> Result<T> {
		let mut stop = std::pin::pin!(stop);
		loop {
			let error = match attempt().await {
				Ok(value) => {
					self.recovered();
					return Ok(value);
				}
				Err(error) => error,
			};
			let Some(delay) = self.failed(what, &error) else {
				return Err(self.explain(what, error));
			};
			tokio::select! {
				biased;
				_ = &mut stop => {
					return Err(error.context(format!("interrupted while {what} was failing")));
				}
				() = tokio::time::sleep(delay) => {}
			}
		}
	}
}

/// File operations that tests can refuse, or fail after the fact.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
	Lock,
	FreeSpace,
	Begin,
	Commit,
	Committed,
	Reopen,
	Status,
	Events,
	EventsWritten,
	Rejected,
	RejectedWritten,
	Read,
	Outcomes,
	Ack,
}

/// Runs before the file operations of capture and the worker. It does nothing
/// unless a test installs a check.
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct Gate(Option<std::sync::Arc<Check>>);

impl std::fmt::Debug for Gate {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Gate").finish_non_exhaustive()
	}
}

type Check = dyn Fn(Step) -> std::io::Result<()> + Send + Sync;

impl Gate {
	pub fn new(check: impl Fn(Step) -> std::io::Result<()> + Send + Sync + 'static) -> Self {
		Self(Some(std::sync::Arc::new(check)))
	}

	/// # Errors
	/// Returns the error a test injected for this step.
	pub fn pass(&self, step: Step) -> std::io::Result<()> {
		self.0.as_ref().map_or(Ok(()), |check| check(step))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use anyhow::Context;
	use rusqlite::ffi;

	fn sqlite(code: i32) -> Error {
		rusqlite::Error::SqliteFailure(
			ffi::Error::new(code),
			Some("unable to open database file: /private/spool/queue.sqlite".into()),
		)
		.into()
	}

	#[cfg(unix)]
	#[test]
	fn refusals_pass_and_everything_else_is_fatal() {
		for code in [
			libc::EPERM,
			libc::EACCES,
			libc::EINTR,
			libc::EAGAIN,
			libc::EBUSY,
			libc::ETIMEDOUT,
			libc::EIO,
		] {
			let error = std::io::Error::from_raw_os_error(code);
			let error = Error::from(error).context("outer").context("outermost");
			assert!(is_transient(&error), "{error:#}");
		}
		for code in [libc::ENOENT, libc::ENOSPC, libc::EEXIST, libc::ENOTDIR] {
			let error = Error::from(std::io::Error::from_raw_os_error(code));
			assert!(!is_transient(&error), "{error:#}");
		}
		for code in [
			ffi::SQLITE_BUSY,
			ffi::SQLITE_BUSY_SNAPSHOT,
			ffi::SQLITE_LOCKED,
			ffi::SQLITE_PERM,
			ffi::SQLITE_AUTH,
			ffi::SQLITE_PROTOCOL,
			ffi::SQLITE_IOERR_LOCK,
			ffi::SQLITE_IOERR_UNLOCK,
			ffi::SQLITE_IOERR_RDLOCK,
			ffi::SQLITE_IOERR,
			ffi::SQLITE_IOERR_WRITE,
			ffi::SQLITE_IOERR_FSYNC,
			ffi::SQLITE_CANTOPEN,
			ffi::SQLITE_READONLY,
			ffi::SQLITE_READONLY_CANTLOCK,
			ffi::SQLITE_READONLY_DBMOVED,
			ffi::SQLITE_READONLY | (6 << 8), // READONLY_DIRECTORY
		] {
			assert!(is_transient(&sqlite(code).context("outer")), "{code}");
		}
		for code in [
			ffi::SQLITE_CORRUPT,
			ffi::SQLITE_NOTADB,
			ffi::SQLITE_CONSTRAINT,
			ffi::SQLITE_CONSTRAINT_PRIMARYKEY,
			ffi::SQLITE_FULL,
			ffi::SQLITE_ERROR,
			ffi::SQLITE_MISUSE,
			ffi::SQLITE_NOLFS,
			IOERR_CORRUPTFS,
			CANTOPEN_SYMLINK,
		] {
			assert!(!is_transient(&sqlite(code)), "{code}");
		}
		assert!(!is_transient(&anyhow::anyhow!(
			"unknown queue database format"
		)));
		assert!(is_transient(&Leaked.into()));
		assert!(is_transient(&QuotaReached { used: 1, quota: 1 }.into()));
	}

	#[test]
	fn descriptions_are_bounded_and_name_no_path() {
		let mut outage = Outage::new("test", Duration::from_secs(1));
		for error in [
			sqlite(ffi::SQLITE_CANTOPEN).context("open /private/spool"),
			std::io::Result::<()>::Err(std::io::Error::other("/private/spool"))
				.context("/private/spool")
				.unwrap_err(),
			anyhow::anyhow!("/private/spool"),
		] {
			outage.note(&"long ".repeat(100), &error);
			outage.note("open the spool", &error);
			let text = &outage.last().unwrap().0;
			assert!(!text.contains("/private"), "{text}");
		}
		outage.note(&"é".repeat(400), &anyhow::anyhow!("x"));
		assert!(outage.last().unwrap().0.len() <= TEXT_BYTES);
	}

	#[test]
	fn every_lock_failure_uses_the_words_supervisors_look_for() {
		for (code, words) in [
			(ffi::SQLITE_BUSY, "database is locked"),
			(ffi::SQLITE_PROTOCOL, "database is locked"),
			(ffi::SQLITE_LOCKED, "database table is locked"),
		] {
			let bare = || {
				let error = ffi::Error::new(code);
				let text = match code {
					ffi::SQLITE_PROTOCOL => "locking protocol",
					_ => words,
				};
				Error::from(rusqlite::Error::SqliteFailure(error, Some(text.into())))
			};
			let mut outage = Outage::new("test", Duration::ZERO);
			assert_eq!(outage.failed("write", &bare()), None);
			assert!(outage.last().unwrap().0.contains(words));
			let text = format!("{:#}", outage.explain("write", bare()));
			assert!(text.contains(words), "{text}");
		}
	}

	#[test]
	fn delays_double_to_their_limit_and_start_over_after_recovery() {
		let refused = || Error::from(std::io::Error::from(ErrorKind::PermissionDenied));
		let mut outage = Outage::new("test", Duration::from_hours(1));
		let delays: Vec<_> = (0..8)
			.map(|_| outage.failed("write", &refused()).unwrap().as_millis())
			.collect();
		assert_eq!(delays, [50, 100, 200, 400, 800, 1_600, 2_000, 2_000]);
		assert_eq!((outage.retries(), outage.attempts()), (8, 8));
		outage.recovered();
		assert_eq!((outage.retries(), outage.attempts()), (8, 0));
		assert!(outage.since().is_none());
		assert_eq!(outage.failed("write", &refused()), Some(FIRST_DELAY));
		// A lock wait was already spent inside SQLite.
		assert_eq!(
			outage.failed("write", &sqlite(ffi::SQLITE_BUSY)),
			Some(FIRST_DELAY)
		);
		assert_eq!(outage.failed("write", &anyhow::anyhow!("logic")), None);

		let mut none = Outage::new("test", Duration::ZERO);
		assert_eq!(none.failed("write", &refused()), None);
		assert!(
			format!("{:#}", none.explain("write", refused())).contains("write kept failing for")
		);
	}

	#[test]
	fn only_a_refusal_without_an_executable_gets_a_few_last_attempts() {
		let refused = || Error::from(std::io::Error::from_raw_os_error(libc::EPERM));
		let io = || Error::from(std::io::Error::from_raw_os_error(libc::EIO));
		let hour = || Outage::new("test", Duration::from_hours(1));
		let mut present = hour().looking_for_executable(|| false);
		let mut gone = hour().looking_for_executable(|| true);
		for _ in 0..10 {
			assert!(present.failed("write", &refused()).is_some());
			for other in [io(), sqlite(ffi::SQLITE_BUSY), sqlite(ffi::SQLITE_IOERR)] {
				assert!(gone.failed("write", &other).is_some());
			}
		}
		assert!(present.executable_gone().is_none() && gone.executable_gone().is_none());
		for error in [
			refused(),
			sqlite(ffi::SQLITE_PERM),
			sqlite(ffi::SQLITE_AUTH),
			sqlite(ffi::SQLITE_IOERR_WRITE).context(Refused),
		] {
			let mut gone = hour().looking_for_executable(|| true);
			for _ in 0..LAST_ATTEMPTS {
				assert!(gone.failed("write", &error).is_some());
			}
			// A lock held by another process is still worth waiting for.
			assert!(gone.failed("write", &sqlite(ffi::SQLITE_BUSY)).is_some());
			let locked = gone.explain("write", sqlite(ffi::SQLITE_BUSY));
			assert!(!locked.is::<ExecutableGone>());
			assert_eq!(gone.failed("write", &error), None);
			let text = format!("{:#}", gone.explain("write", error));
			assert!(text.contains("running executable was removed"), "{text}");
			assert!(!text.contains("/private"), "{text}");
		}
	}

	#[tokio::test]
	async fn a_retry_ends_on_success_exhaustion_or_stop() {
		let refused = || Error::from(std::io::Error::from(ErrorKind::PermissionDenied));
		let mut outage = Outage::new("test", Duration::from_millis(120));
		let mut attempts = 0;
		let value = outage
			.retry("write", std::future::pending::<()>(), async || {
				attempts += 1;
				if attempts < 2 { Err(refused()) } else { Ok(7) }
			})
			.await;
		assert_eq!(value.unwrap(), 7);
		assert!(outage.since().is_none());
		let error = outage
			.retry("write", std::future::pending::<()>(), async || {
				Err::<(), _>(refused())
			})
			.await
			.unwrap_err();
		assert!(is_transient(&error));
		assert!(format!("{error:#}").contains("kept failing"), "{error:#}");
		let mut outage = Outage::new("test", Duration::from_hours(1));
		let error = outage
			.retry("write", std::future::ready(()), async || {
				Err::<(), _>(refused())
			})
			.await
			.unwrap_err();
		assert!(format!("{error:#}").contains("interrupted"), "{error:#}");
	}
}
