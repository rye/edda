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

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecentArgs {
	/// Exclusive journal sequence. Use a decimal string to preserve large values.
	pub(crate) after: Option<EventCursor>,
	/// Up to 64 event names. Omit for all kinds.
	#[schemars(length(max = 64))]
	pub(crate) types: Option<Vec<String>>,
	/// Target page size, 1–100 (default 50). Equal sequences stay together.
	#[schemars(range(min = 1, max = 100))]
	pub(crate) limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub(crate) enum EventCursor {
	Decimal(String),
	Integer(u64),
}

impl EventCursor {
	pub(crate) fn sequence(self) -> anyhow::Result<u64> {
		match self {
			Self::Integer(sequence) => Ok(sequence),
			Self::Decimal(value) => {
				anyhow::ensure!(
					value.bytes().all(|byte| byte.is_ascii_digit()),
					"after must be a decimal u64"
				);
				value
					.parse()
					.map_err(|_out_of_range| anyhow::anyhow!("after must be a decimal u64"))
			}
		}
	}
}

pub(crate) fn valid_event_type(kind: &str) -> bool {
	!kind.is_empty()
		&& kind.len() <= 64
		&& kind.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}
