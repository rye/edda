//! States that the commander tables name.
use serde::Deserialize;
use serde_json::Value;

/// The state of a generation of checkpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum GenerationState {
	/// Its replay is not complete, or nobody has activated it.
	Building,
	/// The one that readers see.
	Active,
	/// Another one replaced it.
	Retired,
	/// Its replay was given up.
	Aborted,
}

/// What is left of the bytes of a checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub(crate) enum PayloadState {
	Resident,
	/// Removed after its generation retired.
	Pruned,
	/// Removed with its generation.
	Aborted,
}

/// How far a change of the archive's authority is, which is a physical rebind or a parser
/// upgrade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub(crate) enum ChangeState {
	/// Recorded. The previous authority still applies.
	Prepared,
	/// The next authority applies, but nothing has checked it.
	Applied,
	Verified,
}

impl ChangeState {
	/// The state of a change that was read as JSON, if it has a known one.
	pub(crate) fn of(change: &Value) -> Option<Self> {
		Self::deserialize(&change["state"]).ok()
	}
}
