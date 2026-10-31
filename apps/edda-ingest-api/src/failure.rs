//! Application failures carry safe codes; HTTP mapping belongs to the route adapter.
#[derive(Debug, Clone, Copy)]
pub(crate) enum FailureKind {
    Invalid,
    Forbidden,
    Conflict,
    Busy,
    Unavailable,
    Internal,
}
#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) kind: FailureKind,
    pub(crate) code: &'static str,
}
pub(crate) fn fail(kind: FailureKind, code: &'static str) -> Failure {
    Failure { kind, code }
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
