use crate::RoleSet;
use serde::Serialize;
use std::fmt;

/// What the login of a service may do with the public data.
///
/// Each capability is a role in the [`RoleSet`]. [`authorize_login`](crate::authorize_login)
/// makes a login a member of it. For the private data of a commander, see
/// [`CommanderCapability`](crate::CommanderCapability).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum ServiceCapability {
	/// For the cache controller, which decides what data is fetched and kept.
	Cache,
	/// For the import worker, which writes fetched data into the catalog.
	Importer,
	/// For programs that only read the public catalog.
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
