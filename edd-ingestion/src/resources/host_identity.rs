//! Which local PostgreSQL instance and volume a measurement belongs to.
use super::ResourcePolicy;
use anyhow::Result;
use serde::Serialize;
use std::path::PathBuf;

/// Which PostgreSQL instance and which volume the measurements would be about.
///
/// [`local_resource_identity`](super::local_resource_identity) prepares it for the operator,
/// who copies the values into the [`ResourcePolicy`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostIdentity {
	/// The data directory of PostgreSQL, without symbolic links.
	pub pg_data_directory: PathBuf,
	/// The number that PostgreSQL gave to this database cluster when it was created, in
	/// decimal.
	pub pg_system_identifier: String,
	/// The device number of the volume that has the data directory, in decimal.
	pub volume_device: String,
	/// A reminder, which is true in each result: only the operator can say that the server is
	/// on this machine, because a Unix socket can be a tunnel to another one.
	pub requires_operator_same_host_untunneled_socket_attestation: bool,
}
impl HostIdentity {
	pub(super) fn matches_volume(&self, policy: &ResourcePolicy) -> bool {
		self.pg_system_identifier == policy.pg_system_identifier
			&& self.volume_device == policy.volume_device
	}
	pub(super) fn matches(&self, policy: &ResourcePolicy) -> Result<bool> {
		Ok(self.matches_volume(policy)
			&& self.pg_data_directory == std::fs::canonicalize(&policy.pg_data_directory)?)
	}
}
