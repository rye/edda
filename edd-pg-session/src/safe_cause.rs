use anyhow::Error;
use sqlx::error::DatabaseError;
use std::io;
use tokio::task::JoinError;

/// Describes an error for a log that must not show private data.
///
/// The text has only what the program itself fixes:
///
/// - the outermost message that the program has as literal text,
/// - the SQLSTATE or the kind of a database error, the kind of an I/O error, the position
///   of a JSON error, or how a task ended.
///
/// Other text of an error can quote journal lines, paths, tokens or connection strings,
/// and is left out. If nothing remains, the result is "internal error". So give errors a
/// literal [`context`](anyhow::Context::context) that says what was tried.
#[must_use]
pub fn safe_cause(error: &Error) -> String {
	// `anyhow!` and `context` keep a literal as `&'static str`. A message with
	// run-time values is a `String`.
	let message = error.downcast_ref::<&'static str>();
	let detail = error.chain().find_map(|cause| {
		if let Some(error) = cause.downcast_ref::<sqlx::Error>() {
			return Some(database(error));
		}
		if let Some(error) = cause.downcast_ref::<serde_json::Error>() {
			return Some(json(error));
		}
		if let Some(error) = cause.downcast_ref::<JoinError>() {
			// The panic hook has already printed the message of a panic.
			let end = if error.is_panic() {
				"panicked"
			} else {
				"was canceled"
			};
			return Some(format!("a task {end}"));
		}
		let error = cause.downcast_ref::<io::Error>()?;
		Some(format!("I/O error ({})", error.kind()))
	});
	match (message, detail) {
		(Some(message), Some(detail)) => format!("{message}: {detail}"),
		(Some(message), None) => (*message).into(),
		(None, Some(detail)) => detail,
		(None, None) => "internal error".into(),
	}
}

fn database(error: &sqlx::Error) -> String {
	match error {
		sqlx::Error::Database(error) => refusal(error.as_ref()),
		sqlx::Error::Io(error) => format!("connection failed ({})", error.kind()),
		sqlx::Error::PoolTimedOut => "no database connection became free in time".into(),
		sqlx::Error::RowNotFound => "the database returned no row".into(),
		_ => "database client error".into(),
	}
}

fn refusal(error: &dyn DatabaseError) -> String {
	let code = error.code().unwrap_or_default();
	let reason = match code.as_ref() {
		"42501" => "permission denied",
		"57014" | "55P03" => "a statement or lock timeout expired",
		_ => "the database refused a statement",
	};
	format!("{reason} (SQLSTATE {code})")
}

fn json(error: &serde_json::Error) -> String {
	if let Some(kind) = error.io_error_kind() {
		return format!("I/O error ({kind})");
	}
	match (error.line(), error.column()) {
		// A value that is already parsed has no position.
		(0, _) => "invalid JSON data".into(),
		(line, column) => format!("invalid JSON at line {line} column {column}"),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use anyhow::{Context, anyhow};
	use std::{borrow::Cow, error::Error as StdError, fmt};

	const PRIVATE: &str = "synthetic-private-value";

	#[derive(Debug)]
	struct Refused(&'static str);
	impl fmt::Display for Refused {
		fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
			f.write_str(PRIVATE)
		}
	}
	impl StdError for Refused {}
	impl DatabaseError for Refused {
		fn message(&self) -> &str {
			PRIVATE
		}
		fn code(&self) -> Option<Cow<'_, str>> {
			Some(self.0.into())
		}
		fn as_error(&self) -> &(dyn StdError + Send + Sync + 'static) {
			self
		}
		fn as_error_mut(&mut self) -> &mut (dyn StdError + Send + Sync + 'static) {
			self
		}
		fn into_error(self: Box<Self>) -> Box<dyn StdError + Send + Sync + 'static> {
			self
		}
		fn kind(&self) -> sqlx::error::ErrorKind {
			sqlx::error::ErrorKind::Other
		}
	}

	fn refused(code: &'static str) -> sqlx::Error {
		sqlx::Error::Database(Box::new(Refused(code)))
	}

	#[test]
	fn an_error_is_described_without_its_private_text() {
		let io = || io::Error::new(io::ErrorKind::PermissionDenied, PRIVATE);
		let syntax = serde_json::from_str::<u8>(&format!("\n\"{PRIVATE}\"")).unwrap_err();
		assert!(syntax.to_string().contains(PRIVATE));
		let shape = serde_json::from_value::<u8>(PRIVATE.into()).unwrap_err();
		for (error, expected) in [
			(
				refused("42501").into(),
				"permission denied (SQLSTATE 42501)",
			),
			(
				refused("23505").into(),
				"the database refused a statement (SQLSTATE 23505)",
			),
			(
				sqlx::Error::Io(io()).into(),
				"connection failed (permission denied)",
			),
			(
				sqlx::Error::PoolTimedOut.into(),
				"no database connection became free in time",
			),
			(
				sqlx::Error::Protocol(PRIVATE.into()).into(),
				"database client error",
			),
			(io().into(), "I/O error (permission denied)"),
			(syntax.into(), "invalid JSON at line 2 column 25"),
			(shape.into(), "invalid JSON data"),
			(anyhow!("a literal"), "a literal"),
			(anyhow!("{PRIVATE}"), "internal error"),
			(anyhow!("path {}", PRIVATE.to_owned()), "internal error"),
			(PRIVATE.parse::<u64>().unwrap_err().into(), "internal error"),
		] {
			let cause = safe_cause(&error);
			assert_eq!(cause, expected);
			assert!(!cause.contains(PRIVATE));
		}
	}

	#[tokio::test]
	async fn a_task_that_ended_early_is_described_without_its_message() {
		let panicked = tokio::spawn(async { panic!("{PRIVATE}") }).await;
		assert_eq!(safe_cause(&panicked.unwrap_err().into()), "a task panicked");
		let task = tokio::spawn(std::future::pending::<()>());
		task.abort();
		assert_eq!(
			safe_cause(&task.await.unwrap_err().into()),
			"a task was canceled"
		);
	}

	#[test]
	fn the_whole_chain_is_searched() {
		let error = Error::new(refused("42501"))
			.context("a literal")
			.context(format!("reading {PRIVATE}"));
		assert_eq!(
			safe_cause(&error),
			"a literal: permission denied (SQLSTATE 42501)"
		);
		let error = Err::<(), _>(anyhow!("inner literal"))
			.with_context(|| format!("reading {PRIVATE}"))
			.unwrap_err();
		assert_eq!(safe_cause(&error), "inner literal");
	}
}
