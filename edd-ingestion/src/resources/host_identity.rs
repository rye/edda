//! Which local PostgreSQL instance and volume a measurement belongs to.
use super::ResourcePolicy;
use anyhow::Result;
use serde::Serialize;
use std::path::PathBuf;

/// Printed for the operator, who copies it into the policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostIdentity {
	/// Canonical path.
	pub pg_data_directory: PathBuf,
	pub pg_system_identifier: String,
	pub volume_device: String,
	/// Always true: a Unix socket can be a tunnel, so only the operator can attest
	/// that the server is on this host.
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
