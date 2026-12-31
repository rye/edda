//! Accounts for the Eddington API: who is asking, what they may do, and what is theirs.
//!
//! Accounts are optional. An API that is reachable from the internet uses them so that
//! several people can sign in, as administrators or as ordinary users. This crate has the
//! routes for the browser, the checks for the API's own routes, and the database behind
//! both.
//!
//! **Everybody with an account can see every commander.** Commanders do not belong to
//! accounts, not even to the one that paired their collector. So give accounts only to
//! people who may see all of it.
//!
//! # Concepts
//!
//! - An **account** belongs to one person. It is either an administrator or an ordinary
//!   user.
//! - People sign in with a **passkey**: a key that their device or password manager keeps
//!   for one domain. There are no passwords.
//! - A **link** lets somebody create a passkey who has none yet, or who has lost it. An
//!   administrator makes it on the account page, or an operator with `eddington
//!   accounts`. It works once.
//! - Signing in starts a **session**, which the browser keeps as a cookie. It ends after
//!   90 days, or 14 days after its last request.
//! - A **collector** is the program that uploads the game's journal from a player's PC.
//!   It is **paired**: it shows a code, a signed-in user enters the code, and the
//!   collector gets a credential of its own.
//! - **Bookmarks**, **colony plans** and **stances** are lists that belong to one
//!   account. Nobody else gets to see them through the API, not even an administrator.
//!
//! [`Session::can`] decides who may do what. Everything is stored in the schema
//! `edd_account` of a PostgreSQL database. The file `docs/ACCOUNTS.md` in the repository
//! explains the setup.
//!
//! # Use in a server
//!
//! 1. Create the schema once, with [`install`] or on the command line with `eddington
//!    accounts install`. Then create the first administrator with `eddington accounts add
//!    <email> <name> --admin`. It prints the link with which this person creates a
//!    passkey. [`run_cli`] has the other commands.
//! 2. Read a [`Config`] from the settings, call [`Config::rebased`] on it, and open it
//!    with [`Accounts::open`].
//! 3. Add [`Accounts::routes`] to the server's router, and run [`Accounts::watch`] in a
//!    task of its own.
//! 4. In each of the server's own routes, call [`Accounts::authorize`], and then ask
//!    [`Session::can`] before you do anything. `authorize` alone only says that somebody
//!    is signed in.
//! 5. For an answer that goes on, such as an event stream, keep [`Session::guard`] and
//!    end the answer with it.
//!
//! ```
//! use axum::{Router, http::{HeaderMap, Method}, response::{IntoResponse, Response}};
//! use edd_accounts::{Accounts, Config, Failure, Operation, Resource};
//! use tokio::sync::watch;
//!
//! async fn routes(config: &Config, stopping: watch::Receiver<bool>) -> anyhow::Result<Router> {
//!     let accounts = Accounts::open(config).await?;
//!     tokio::spawn(accounts.clone().watch(stopping));
//!     Ok(accounts.routes())
//! }
//!
//! async fn show(accounts: &Accounts, method: &Method, headers: &HeaderMap) -> Response {
//!     let session = match accounts.authorize(method, headers).await {
//!         Ok(session) => session,
//!         Err(answer) => return answer,
//!     };
//!     if !session.can(Operation::Read, Resource::Maintenance) {
//!         return Failure::AdminRequired.into_response();
//!     }
//!     "Only for administrators.".into_response()
//! }
//!
//! let config: Config = serde_json::from_value(serde_json::json!({
//!     "database": "example",
//!     "user": "example_api",
//!     "domain": "example.com",
//!     "origin": "https://app.example.com",
//! }))?;
//! config.validate()?;
//! # Ok::<(), anyhow::Error>(())
//! ```
//!
//! # Collectors
//!
//! A collector sends its credential with each upload. [`Accounts::collector`] checks it,
//! and [`Collector::reports`] says whether the collector may upload for a commander.
//!
//! The first time that a journal names a commander, the collector reports it.
//! [`Accounts::report_commander`] answers with a [`Decision`]. Before the API stores any
//! event, a person must have accepted the commander, or the API's own settings must
//! already have it. Then the API calls [`Accounts::link_commander`] with its own ID for
//! the commander. At its next start it finds the commanders that it added this way with
//! [`Accounts::added_commanders`].
//!
//! This crate does not know the commanders in the API's settings. If the API has the journal
//! of this collector for one of them already, no person has to accept that commander: the API
//! links it at once, even while the decision is [`Decision::Waiting`].
//!
//! One ID belongs to one collector. If the same player uses a second PC, the commander
//! gets a second ID there, with a history of its own.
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
