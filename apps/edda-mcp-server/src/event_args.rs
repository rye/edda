use rmcp::schemars;
use serde::Deserialize;
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WaitArgs {
    /// Journal kinds to observe. Names only; raw payloads are never returned. At most 16.
    #[schemars(length(min = 1, max = 16))]
    pub(crate) types: Vec<String>,
    /// Total caller-initiated wait deadline, 1–20 seconds; not autonomous push.
    #[serde(default = "default_timeout")]
    #[schemars(range(min = 1, max = 20))]
    pub(crate) timeout_seconds: u64,
    /// Maximum returned compact summaries, 1–20.
    #[serde(default = "default_max_events")]
    #[schemars(range(min = 1, max = 20))]
    pub(crate) max_events: usize,
}
fn default_timeout() -> u64 {
    10
}
fn default_max_events() -> usize {
    10
}
