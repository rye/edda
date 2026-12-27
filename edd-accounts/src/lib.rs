//! Accounts that sign in with passkeys, and the sessions that they start.
//! [docs/ACCOUNTS.md](../../docs/ACCOUNTS.md) explains the setup.
mod bookmarks;
mod ceremony;
mod cli;
#[cfg(test)]
mod collector_tests;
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
#[cfg(test)]
mod tests;

pub use bookmarks::{BookmarkChange, BookmarkRemoval, MOST_BOOKMARKS, NewBookmarks};
pub use cli::run_cli;
pub use config::Config;
pub use database::{bookmarks::Bookmark, install};
pub use failure::Failure;
pub use live::Guard;
pub use permission::{Operation, Resource};
pub use service::{Accounts, AddedCommander, Collector, Decision, Report, Session};
