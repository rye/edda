//! Minimum private location projection. Never a public catalog observation.
use crate::{CommanderId, PositionLy};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// Where a commander is, for the cache that prefers systems near them.
///
/// The server that keeps the journal gives this to the cache, at
/// `GET /internal/v1/commander-interest`, and nothing else about the commander. It is
/// private: don't put it into the public database. Values that were read from JSON are not
/// checked until [`validate`](Self::validate) is called.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoarseInterest {
	/// The version of this message. [`validate`](Self::validate) accepts only 1.
	pub schema_version: u32,
	/// The commander. A cache follows one, and refuses the location of another.
	pub commander_id: CommanderId,
	/// Which build of the commander's data the location comes from, as 64 hex digits.
	///
	/// The server makes a new build when it reads the whole journal again, for example
	/// with a newer parser. Revisions of different builds can't be compared, so the cache
	/// keeps the old location until an operator approves the change.
	pub source_generation: String,
	/// How far the journal was read: the number of the last journal record.
	///
	/// Within one build it only grows. The cache ignores a message with a lower number
	/// than it has seen.
	pub source_revision: u64,
	/// The position of the system where the commander last was.
	///
	/// `None` means that no location is known.
	pub confirmed_position: Option<PositionLy>,
	/// When the game says that the commander was there, in the text of the journal event.
	///
	/// [`validate`](Self::validate) checks its length, but not that it is a time.
	pub observed_at: Option<String>,
	/// When the server received that journal event: seconds since 1970, by the server's
	/// clock.
	///
	/// `None` if there is no position, or if the time is not known.
	pub received_at_unix: Option<u64>,
	/// Whether journal records may be missing or are still waiting to be read.
	///
	/// If it is true, the commander may have moved on. The cache then treats the location
	/// as old.
	pub transport_gap: bool,
}
impl CoarseInterest {
	/// Checks that the fields are valid and fit together.
	///
	/// It does not check whether the location is recent.
	///
	/// # Errors
	///
	/// Returns an error if the version is not 1, the build is not 64 hex digits, a
	/// coordinate is not finite, [`observed_at`](Self::observed_at) is longer than 64
	/// bytes or has control characters, or there is a time without a position.
	pub fn validate(&self) -> Result<()> {
		ensure!(self.schema_version == 1, "unsupported interest schema");
		ensure!(
			self.source_generation.len() == 64
				&& self
					.source_generation
					.bytes()
					.all(|b| b.is_ascii_hexdigit()),
			"invalid interest generation"
		);
		if let Some(p) = self.confirmed_position {
			p.validate()?;
		}
		ensure!(
			self.observed_at
				.as_ref()
				.is_none_or(|t| t.len() <= 64 && !t.chars().any(char::is_control)),
			"invalid bounded observation time"
		);
		ensure!(
			self.confirmed_position.is_some()
				|| (self.observed_at.is_none() && self.received_at_unix.is_none()),
			"unlocated interest has source times"
		);
		Ok(())
	}
}
