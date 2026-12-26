use crate::RoleSet;
use serde::Serialize;
use std::fmt;

/// What a service login is allowed to do. Each one is a role in the [`RoleSet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum ServiceCapability {
	Cache,
	Importer,
	Reader,
}

impl ServiceCapability {
	pub(crate) const ALL: [Self; 3] = [Self::Cache, Self::Importer, Self::Reader];

	/// The role that logins with this capability are members of.
	pub(crate) fn role(self, roles: &RoleSet) -> &str {
		match self {
			Self::Cache => &roles.cache_runtime,
			Self::Importer => &roles.importer_runtime,
			Self::Reader => &roles.public_reader,
		}
	}

	/// The name that the command line, its reports and the audit queries use.
	pub(crate) fn as_str(self) -> &'static str {
		match self {
			Self::Cache => "cache",
			Self::Importer => "importer",
			Self::Reader => "reader",
		}
	}
}

impl fmt::Display for ServiceCapability {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(self.as_str())
	}
}
