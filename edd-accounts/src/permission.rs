//! What an account may do. Every decision is made here.
use crate::database::Account;
use uuid::Uuid;

/// What someone wants to do with a [`Resource`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
	/// Look at it.
	Read,
	/// Change it, add to it or remove it.
	Change,
}

/// What someone wants to use, for [`Session::can`](crate::Session::can).
///
/// Where there is an ID, it is that of the account to which the thing belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Resource {
	/// What the dashboard shows players: every commander, and the galaxy.
	Dashboard,
	/// How the installation runs. Only administrators have access.
	///
	/// This is for example imports and their coverage, the live capture of public data,
	/// and the maintenance and speed of the database.
	Maintenance,
	/// Everyone's accounts, and their history. Only administrators have access.
	People,
	/// The passkeys, sessions and address of this account.
	Account(Uuid),
	/// Everyone's collectors. Only administrators have access.
	Collectors,
	/// A collector that this account has approved, with its commanders.
	///
	/// The ID is that of the account, not that of the collector.
	Collector(Uuid),
	/// The bookmarks of this account. Nobody else has access, not even an administrator.
	Bookmarks(Uuid),
	/// The colony plans of this account. Nobody else has access, as with bookmarks.
	ColonyPlans(Uuid),
	/// Whom the commanders of this account support or oppose.
	///
	/// Nobody else has access, as with bookmarks.
	Stances(Uuid),
	/// Searches that go on in the background after their request.
	///
	/// Only administrators have access. The API shows them only their own.
	DeepSearches,
}

impl Account {
	/// Administrators may do everything but look into what belongs to one account alone.
	/// Users may read the dashboard, and manage their own account, collectors, bookmarks,
	/// colony plans and stances.
	pub(crate) fn can(&self, operation: Operation, resource: Resource) -> bool {
		match resource {
			Resource::Bookmarks(owner)
			| Resource::ColonyPlans(owner)
			| Resource::Stances(owner) => owner == self.id,
			_ if self.is_admin => true,
			Resource::Dashboard => operation == Operation::Read,
			Resource::Account(owner) | Resource::Collector(owner) => owner == self.id,
			Resource::Maintenance
			| Resource::People
			| Resource::Collectors
			| Resource::DeepSearches => false,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn users_read_the_dashboard_and_manage_only_what_is_theirs() {
		let account = |is_admin| Account {
			id: Uuid::from_u128(1),
			email: String::new(),
			name: String::new(),
			is_admin,
		};
		let (own, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
		for (owner, allowed) in [(own, true), (other, false)] {
			for operation in [Operation::Read, Operation::Change] {
				for is_admin in [false, true] {
					for resource in [
						Resource::Bookmarks(owner),
						Resource::ColonyPlans(owner),
						Resource::Stances(owner),
					] {
						let may = account(is_admin).can(operation, resource);
						assert_eq!(may, allowed, "{operation:?} {resource:?} {is_admin}");
					}
				}
			}
		}
		for (resource, reads, changes) in [
			(Resource::Dashboard, true, false),
			(Resource::Account(own), true, true),
			(Resource::Collector(own), true, true),
			(Resource::Account(other), false, false),
			(Resource::Collector(other), false, false),
			(Resource::Maintenance, false, false),
			(Resource::People, false, false),
			(Resource::Collectors, false, false),
			(Resource::DeepSearches, false, false),
		] {
			for (operation, allowed) in [(Operation::Read, reads), (Operation::Change, changes)] {
				let user = account(false).can(operation, resource);
				assert_eq!(user, allowed, "{operation:?} {resource:?}");
				assert!(account(true).can(operation, resource));
			}
		}
	}
}
