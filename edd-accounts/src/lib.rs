//! Accounts that sign in with passkeys, and the sessions that they start.
//! [docs/ACCOUNTS.md](../../docs/ACCOUNTS.md) explains the setup.
mod ceremony;
mod cli;
mod config;
mod database;
mod failure;
mod live;
mod relying_party;
mod routes;
mod secret;
mod service;
#[cfg(test)]
mod tests;

pub use cli::run_cli;
pub use config::Config;
pub use database::install;
pub use live::Guard;
pub use service::{Accounts, Session};
