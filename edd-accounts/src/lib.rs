//! Accounts that sign in with passkeys, and the sessions that they start.
//! [docs/ACCOUNTS.md](../../docs/ACCOUNTS.md) explains the setup.
mod bookmarks;
mod ceremony;
mod cli;
#[cfg(test)]
mod collector_tests;
mod colony_plans;
mod config;
mod database;
mod device;
mod failure;
#[cfg(test)]
mod link_tests;
mod live;
mod mail;
#[cfg(test)]
mod move_tests;
mod permission;
mod relying_party;
mod routes;
mod secret;
mod service;
mod stances;
#[cfg(test)]
mod tests;
mod text;

pub use bookmarks::{BookmarkChange, BookmarkRemoval, MOST_BOOKMARKS, NewBookmarks};
pub use cli::run_cli;
pub use colony_plans::{
	ColonyPlanChange, ColonyPlanRemoval, MOST_COLONY_PLANS, MOST_PLAN_BYTES, Saved,
};
pub use config::Config;
pub use database::{bookmarks::Bookmark, colony_plans::ColonyPlan, install};
pub use failure::Failure;
pub use live::Guard;
pub use permission::{Operation, Resource};
pub use service::{Accounts, AddedCommander, Collector, Decision, Report, Session};
pub use stances::{MOST_STANCES, Stance, StanceChanges, StancesResponse};
