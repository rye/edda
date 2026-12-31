use anyhow::{Result, ensure};
use edd_commander_state::CheckpointBounds;
use edd_domain::{CollectorId, CommanderId};
use serde::{Deserialize, Serialize};

/// Whose journal a database holds, and how large it may become.
///
/// The operator writes it once, as a file.
/// [`configure_profile`](crate::configure_profile) stores it, and it cannot be changed
/// afterwards.
///
/// The limits protect the server from a history that is larger than planned. A record
/// that would exceed one is refused with an error, and nothing is deleted. Records that
/// the server gets twice count once. No function raises a limit later, so leave room for
/// many years.
///
/// [Audited operations](crate#audited-operations), and so also backups, work only up to
/// the highest [`RebindLimits`](crate::RebindLimits). They allow fewer records, files and
/// bytes than a profile can.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommanderProfile {
	/// Identifies the commander in the database. The operator makes up a UUID, which must
	/// not be all zeros and must differ from that of every other commander.
	pub profile_id: uuid::Uuid,
	/// The name of the commander in Eddington, such as for the option `--commander`. It
	/// must differ from that of every other commander in the database.
	pub commander_id: CommanderId,
	/// The collector that sends the journal: the same as
	/// [`edd_journal_protocol::JournalBatch::collector_id`].
	pub collector_id: CollectorId,
	/// The stream that the collector sends: 1 to 128 ASCII letters, digits or `-_.:`. The
	/// collector makes it up, so it is known only after the collector has run once.
	pub stream_id: String,
	/// The most records in the index: 1 to 5,000,000.
	pub max_history_records: u32,
	/// The most bytes of all journal lines together: 1 byte to 1 TiB.
	pub max_raw_bytes: u64,
	/// The most bytes of all archive files together: 1 byte to 1 TiB. It should be larger
	/// than `max_raw_bytes`, since a line takes more space in such a file.
	pub max_archive_bytes: u64,
	/// The most archive files: 1 to 1,000,000. Each call of
	/// [`OnlineArchive::append`](crate::OnlineArchive::append) creates one.
	pub max_artifacts: u32,
	/// How large a checkpoint may be, and how many things of each kind it may hold. The
	/// crate `edd-commander-state` has this type and the possible values. If the state
	/// outgrows them, no more records are processed, so rather choose them too large.
	pub checkpoint: CheckpointBounds,
}
impl CommanderProfile {
	/// Checks the profile ID, the stream ID and the limits.
	///
	/// # Errors
	///
	/// Returns an error if one of them is outside the range that its field allows.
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
/// The names of the four database roles of a commander.
///
/// Each role gives a part of Eddington only the access that it needs. This crate only
/// defines the names. The crate `edd-runtime` creates the roles, stores the names in the
/// database, and makes each login of the server a member of one of the last three.
///
/// The default names are `edda_cmd_owner`, `edda_cmd_ingest`, `edda_cmd_reader` and
/// `edda_cmd_interest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommanderRoles {
	/// Owns the tables. All commanders of a database share it.
	pub owner: String,
	/// For the connection that stores records and moves the active checkpoint: that of
	/// the server for [`OnlineArchive`](crate::OnlineArchive).
	pub ingest: String,
	/// For reading the active checkpoint, with
	/// [`read_runtime_context`](crate::read_runtime_context). It cannot read the index or
	/// the profile.
	pub reader: String,
	/// For reading only the commander's position, and when it was reported.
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
	/// The default names with `prefix` instead of `edda`.
	///
	/// [`validate`](Self::validate) accepts them only if the prefix is `edd` or `edda`,
	/// or begins with `edd_` or `edda_`.
	#[must_use]
	pub fn with_prefix(prefix: &str) -> Self {
		Self {
			owner: format!("{prefix}_cmd_owner"),
			ingest: format!("{prefix}_cmd_ingest"),
			reader: format!("{prefix}_cmd_reader"),
			interest: format!("{prefix}_cmd_interest"),
		}
	}
	/// The names for a further commander in the same database.
	///
	/// The owner stays the same. The others get the first eight digits of the profile ID
	/// at their end, since each of them belongs to one commander.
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
	/// All four names, in the order of the fields.
	#[must_use]
	pub fn names(&self) -> [&str; 4] {
		[&self.owner, &self.ingest, &self.reader, &self.interest]
	}
	/// Checks that the four roles have valid and different names.
	///
	/// A name begins with `edda_` or `edd_`, has at most 63 characters, and only
	/// lowercase ASCII letters, digits and underscores.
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
