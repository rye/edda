//! Application failures carry safe codes; HTTP mapping belongs to the route adapter.
#[derive(Debug, Clone, Copy)]
pub(crate) enum FailureKind {
	Invalid,
	Forbidden,
	NotFound,
	Conflict,
	Busy,
	Unavailable,
	Internal,
}
#[derive(Debug, Clone, Copy)]
pub(crate) struct Failure {
	pub(crate) kind: FailureKind,
	pub(crate) code: &'static str,
}
pub(crate) fn fail(kind: FailureKind, code: &'static str) -> Failure {
	Failure { kind, code }
}
/// Prints the cause that a fixed code hides from the client.
pub(crate) fn log_cause(code: &str, error: impl Into<anyhow::Error>) {
	warn(
		&format!("a request failed with the error \"{code}\""),
		error,
	);
}
/// Prints what could not be done, and why. `what` is a sentence for the operator, without
/// anything private.
pub(crate) fn warn(what: &str, error: impl Into<anyhow::Error>) {
	eprintln!(
		"warning: {what}: {}",
		edd_pg_session::safe_cause(&error.into())
	);
}
/// The service is unavailable because of an error whose cause only the log gets.
pub(crate) fn unavailable(code: &'static str, error: impl Into<anyhow::Error>) -> Failure {
	log_cause(code, error);
	fail(FailureKind::Unavailable, code)
}
#[derive(Debug)]
pub(crate) enum StoreFailure {
	StreamConflict,
	RestartRequired,
}
impl std::fmt::Display for StoreFailure {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(match self {
			Self::StreamConflict => "stream_conflict: explicit handover required",
			Self::RestartRequired => "store_failed: restart required after persistence uncertainty",
		})
	}
}
impl std::error::Error for StoreFailure {}
