use anyhow::{Result, ensure};
use edd_commander_state::CheckpointBounds;
use edd_domain::{CollectorId, CommanderId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommanderProfile {
	pub profile_id: uuid::Uuid,
	pub commander_id: CommanderId,
	pub collector_id: CollectorId,
	pub stream_id: String,
	pub max_history_records: u32,
	pub max_raw_bytes: u64,
	pub max_archive_bytes: u64,
	pub max_artifacts: u32,
	pub checkpoint: CheckpointBounds,
}
impl CommanderProfile {
	/// Checks the stream ID and the limits against the supported ranges.
	///
	/// # Errors
	///
	/// Returns an error if the profile or its resource limits violate the supported bounds.
	pub fn validate(&self) -> Result<()> {
		ensure!(
			!self.profile_id.is_nil()
				&& !self.stream_id.is_empty()
				&& self.stream_id.len() <= 128
				&& self
					.stream_id
					.bytes()
					.all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c)),
			"invalid fixed commander profile/stream identity"
		);
		ensure!(
			(1..=5_000_000).contains(&self.max_history_records)
				&& (1..=1_099_511_627_776).contains(&self.max_raw_bytes)
				&& (1..=1_099_511_627_776).contains(&self.max_archive_bytes)
				&& (1..=1_000_000).contains(&self.max_artifacts),
			"commander history requires finite explicit budgets"
		);
		self.checkpoint.validate()
	}
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommanderRoles {
	pub owner: String,
	pub ingest: String,
	pub reader: String,
	pub interest: String,
}
impl Default for CommanderRoles {
	fn default() -> Self {
		Self {
			owner: "edda_cmd_owner".into(),
			ingest: "edda_cmd_ingest".into(),
			reader: "edda_cmd_reader".into(),
			interest: "edda_cmd_interest".into(),
		}
	}
}
impl CommanderRoles {
	#[must_use]
	pub fn with_prefix(prefix: &str) -> Self {
		Self {
			owner: format!("{prefix}_cmd_owner"),
			ingest: format!("{prefix}_cmd_ingest"),
			reader: format!("{prefix}_cmd_reader"),
			interest: format!("{prefix}_cmd_interest"),
		}
	}
	/// Roles for a further commander in the same database. The owner is shared,
	/// because it owns the one schema; each service role belongs to one commander.
	#[must_use]
	pub fn for_another(&self, profile_id: uuid::Uuid) -> Self {
		let id = &profile_id.simple().to_string()[..8];
		Self {
			owner: self.owner.clone(),
			ingest: format!("{}_{id}", self.ingest),
			reader: format!("{}_{id}", self.reader),
			interest: format!("{}_{id}", self.interest),
		}
	}
	#[must_use]
	pub fn names(&self) -> [&str; 4] {
		[&self.owner, &self.ingest, &self.reader, &self.interest]
	}
	/// Checks that the four roles have valid and different names.
	///
	/// # Errors
	///
	/// Returns an error if two roles have the same name, or a name is invalid.
	pub fn validate(&self) -> Result<()> {
		let names = self.names();
		ensure!(
			names
				.iter()
				.collect::<std::collections::BTreeSet<_>>()
				.len()
				== 4,
			"commander role identities must be distinct"
		);
		for name in names {
			ensure!(
				(name.starts_with("edda_") || name.starts_with("edd_"))
					&& name.len() <= 63
					&& name
						.bytes()
						.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'),
				"invalid bounded commander SQL role name"
			);
		}
		Ok(())
	}
}
