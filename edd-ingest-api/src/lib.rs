//! The Eddington server: it receives a commander's journal, works out the commander's
//! state from it, and answers questions about the commander and the galaxy over HTTP.
//!
//! Start it alone with `eddington ingest-api`, or together with the dashboard with
//! `eddington run`. One server can serve several commanders, each with their own collector.
//! The documentation of the program `eddington` shows how all parts work together.
//!
//! # Who uses it
//!
//! Each kind of client has its own secret, a *token*, and can only do what the token
//! allows:
//!
//! - *Collectors* on the gaming PCs send the lines of the journal, and the companion files
//!   that the game writes beside it. They use the paths `/v1/collector/...`. A collector
//!   cannot read anything. [`edd_journal_protocol`] defines the messages.
//! - *Readers* ask for the state of a commander, `/v1/commander/...`, follow the events
//!   while they happen, `/v1/commander/events`, and search the galaxy, `/v1/galaxy/...`.
//!   Examples are the MCP server and the events client. One token is for all commanders.
//!   The query parameter `commander` says which one is meant, if there are several.
//!   [`edd_events`] explains how to follow the events without missing one.
//! - The *cache controller* may only learn where the commander is, from
//!   `/internal/v1/commander-interest`.
//! - The *dashboard* in a browser uses `/v1/dashboard/...`. If accounts are set up, people
//!   sign in, and the token of the readers opens only a few reports there. Without accounts,
//!   that token opens the whole dashboard, also what changes something. The setting
//!   `dashboard_trusted_devices` opens it to everybody who can reach the server, and is off
//!   by default. `eddington ui` has a setting of the same name, which decides for everybody
//!   who comes through it.
//! - *Everyone*, without a token or an account, can do a limited galaxy search at
//!   `/v1/public/search/...`, but only if the settings allow it.
//!
//! `/health/live` and `/health/ready` need no token either. They tell whether the server
//! runs, and nothing about a commander.
//!
//! # The way of a journal line
//!
//! 1. A collector sends a batch of lines. The server checks the token and the order, and
//!    stores the lines unchanged in the *archive*, a folder of its own for each commander.
//! 2. It confirms only lines that are stored, so the collector can forget those.
//! 3. It processes them in order, and updates the commander's state. [`edd_commander_state`]
//!    has the rules for this.
//! 4. It tells the connected readers what happened.
//!
//! The archive is the original, and the state can always be computed again from it. The
//! server does so at each start. If a commander has an index in PostgreSQL, as
//! [`edd_commander`] describes, a part of the state is also saved there after each step: for
//! example the location, the materials and the bodies around the commander. The server goes
//! on with that part where it stopped, and reads the archive for the rest.
//!
//! # Parts
//!
//! The modules are private. From the outside to the inside, they are:
//!
//! - *Start*: the settings, the tokens, and opening each commander. A commander that
//!   cannot be opened does not stop the others. The server refuses to start only if none
//!   can be opened.
//! - *HTTP*: limits, the check of the token, and which of several commanders a request is
//!   about.
//! - *Storage of the journal*: one implementation with files alone, and one with an index in
//!   PostgreSQL. The other parts work with both.
//! - *Views of a commander*: such as the ranks, missions, ships, trades, plotted routes and
//!   visited markets.
//! - *Galaxy*: searches in the public galaxy database, including searches that run in the
//!   background, and measurements of what searches cost.
//! - *Dashboard and accounts*: the feeds of the dashboard, and *pairing*, by which a user
//!   lets a new collector in. [`edd_accounts`] handles the accounts.
//! - *Embedded services*: if the settings ask for it, the same process also records the
//!   public EDDN feed and keeps the galaxy database up to date.
//!
//! The archive of a commander is required. PostgreSQL is not: without a database, for
//! example, there are no galaxy searches and no accounts, but the journal is still received.
//!
//! # Settings
//!
//! They come from the command line and from the table `[edd-ingest-api]` of the
//! configuration file, usually `eddington.toml`. [`edd_config`] describes how the file is
//! found, and which value is used if there are several. The option `--help` lists all
//! options, and each has the same name in the file, with `_` instead of `-`.
//!
//! These are required:
//!
//! - `data_dir`: the folder for the archive and the companion files. No other program may write
//!   to it while the server runs. `eddington journal-projector` only reads it, so it can run at
//!   the same time.
//! - `collector_id`: the ID of the collector that may send the journal, 1 to 128 characters.
//!   You choose it, and give the collector the same one.
//! - `token_file`: the file with the token of this collector.
//! - `reader_token_file`: the file with the token of the readers. It must be another token.
//!
//! `eddington admin create-token` makes a token file. So this is enough for a server that
//! the programs on the same computer can use:
//!
//! ```toml
//! [edd-ingest-api]
//! data_dir = "journal"
//! collector_id = "gaming-pc"
//! token_file = "secrets/collector.token"
//! reader_token_file = "secrets/reader.token"
//! ```
//!
//! Some others are:
//!
//! - `bind`: the address of the server, by default `127.0.0.1:8733`. Only programs on the
//!   same computer can reach that. A collector on another PC needs another address here, or
//!   a proxy in front of the server.
//! - `tls_cert_file` and `tls_key_file`: turn on HTTPS, and only both together.
//! - `commander_id`: the ID of the commander, by default `local`.
//! - `interest_token_file`: the file with the token of the cache controller.
//! - `galaxy_database` and `galaxy_user`: the PostgreSQL database for the galaxy searches,
//!   and the login for reading it. The operator creates the login and lets it read the
//!   schema `galaxy`, as `docs/GALAXY-SEARCH.md` in the repository describes.
//! - `dashboard_database` and `dashboard_maintenance_user`: the database whose maintenance
//!   the dashboard shows, and the login for that. It must be the database with the schema
//!   `edda_galaxy`. `eddington galaxy migrate --dashboard-login LOGIN` gives the login its
//!   rights. It can then also ask the running maintenance for a dump or a new map. The
//!   maintenance inside this server can't build a map: see [`edd_galaxy_sync::maintenance`].
//!   `eddington ui` reads the map with the same two settings.
//! - `journal_parser_version`: which version of the parser reads the journal, if the
//!   commander has no index. For a commander in the settings the default is the oldest, 1,
//!   which misses some changes of the materials. For something new, choose
//!   [the newest](edd_commander_state::MATERIAL_SPEND_PARSER_VERSION), which is the default
//!   for commanders that paired collectors add. You can change it at any time and restart.
//!   Remove it when you turn on the index, or the server does not start: an index has a
//!   version of its own, and the first one in a database must begin with 1.
//! - `commander_sql_config`: turns on the index of the commander, as
//!   [described below](#the-index-of-a-commander).
//!
//! These parts have a table inside `[edd-ingest-api]`. A part whose table is missing is
//! off:
//!
//! - `commanders` has a table for each further commander, up to 15, named by the
//!   commander's ID. In it, `data_dir`, `collector_id` and `token_file` are required.
//! - `eddn` records the public EDDN feed.
//! - `maintenance` keeps the galaxy database up to date. It also needs the environment
//!   variable `DATABASE_URL`, with the address of the database it writes to.
//! - `accounts` lets people sign in: see [`edd_accounts::Config`]. If paired collectors add
//!   commanders, their archives are in the folder `commanders_dir`. By default it is beside
//!   `data_dir`, and has the same name with `-commanders` at the end.
//! - `public_search` allows limited searches without an account, if its `enabled` is `true`.
//!   It needs `accounts` and `galaxy_database`.
//! - `deep_searches` allows long searches in the background. It needs `accounts` and
//!   `galaxy_database`.
//! - `search_comparisons` runs a few of the searches that stopped early once more, with more
//!   time, and compares the results. It needs `galaxy_database`.
//!
//! The server does not start if a setting is missing or invalid.
//!
//! # The index of a commander
//!
//! First let the server run without an index until the collector has sent some lines. Then
//! stop it, and prepare the database with the commands of
//! [`edd_runtime::commander_operator`]. Their `archive_dir` is the commander's `data_dir`.
//! The last step gives the server this private JSON file, whose path is the setting
//! `commander_sql_config`:
//!
//! - `version` is 1.
//! - `authority` is the authority of the commander, as the command `prepare-api` has printed
//!   it. A parser upgrade and a rebind after a restore make a new one, which must be put
//!   here.
//! - `socket_dir`, `port` and `database` say where PostgreSQL is. It is only reached through
//!   a Unix socket.
//! - `writer`, `reader` and `interest` are the three logins of the commander, with the
//!   capabilities `ingest`, `reader` and `interest`. Each has a `username`, and a
//!   `password_file` if it needs a password.
//!
//! Use absolute paths in this file. Only its owner may have access to it, and to the files
//! with passwords.
//!
//! [`edd_runtime::backup`] describes how to back up an archive, with or without an index.
//!
//! # Token file or pairing
//!
//! A collector gets in with a token file that a setting names, or by *pairing*, for which a
//! signed-in user confirms it in the dashboard. Both work at the same time. Pairing needs
//! accounts, and `collector_id` and `token_file` are required also if every collector is
//! paired. If a paired collector has that `collector_id`, and the commander of the settings
//! has no journal yet, the first commander that it reports and a user accepts becomes this
//! one. Others get archives of their own.
//!
//! # Interface of this crate
//!
//! It is small, since the `eddington` program is meant to be the only caller:
//! [`Settings::parse_from`] and [`Settings::run`] are the server, [`run_admin`] creates
//! tokens and asks a running server, and [`run_audit`] checks copied journal files.
//!
//! The server does not read the game's files itself. That is the task of the collector,
//! which can run on another computer.
mod analyzed_organics;
mod announcements;
mod application;
#[cfg(test)]
mod commander_details_tests;
#[cfg(test)]
mod commander_fixtures_tests;
mod commander_profile;
#[cfg(test)]
mod commander_profile_tests;
mod commanders;
mod community_goals;
mod companion;
mod config;
mod construction;
mod construction_haul;
mod credentials;
mod crime_debts;
mod dashboard;
mod database;
mod deep_searches;
mod eddn_capture;
mod engineers;
mod event_presentation;
mod event_ws;
mod expeditions;
mod faction_reputation;
mod failure;
mod footfall;
mod freshness;
mod galaxy;
mod http_boundary;
mod interest_view;
mod inventory_view;
mod legacy;
mod market_diff;
mod market_history;
mod missions;
mod owned_ships;
mod pairing;
mod plotted_routes;
mod powerplay;
mod private_views;
mod public_search;
mod ranks;
mod read_models;
mod recent_events;
mod routes;
mod search_metrics;
mod sql_backend;
mod startup;
mod store_reads;
mod system_survey;
mod technology_brokers;
mod trades;
mod unsold_data;
mod vouchers;
mod wealth;
mod work;
use application::{App, StoreAuthority};
use credentials::{Credential, Credentials};
use edd_events::valid_event_type;
use legacy::Store;
use routes::ingest;
#[cfg(test)]
use routes::router;
use serde_json::Value;
pub use startup::Settings;
use std::time::{SystemTime, UNIX_EPOCH};
fn now() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.unwrap_or_default()
		.as_secs()
}

#[cfg(test)]
fn event_unix(timestamp: Option<&str>) -> Option<u64> {
	let parsed = chrono::DateTime::parse_from_rfc3339(timestamp?).ok()?;
	u64::try_from(parsed.timestamp()).ok()
}
fn timestamp(value: &Value) -> Option<String> {
	value
		.get("timestamp")
		.and_then(Value::as_str)
		.map(str::to_owned)
}
fn decimal_address(v: Option<&Value>) -> Option<String> {
	match v? {
		Value::String(s) => s.parse::<u64>().ok().map(|n| n.to_string()),
		Value::Number(n) => n.as_u64().map(|n| n.to_string()),
		_ => None,
	}
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod accounts_tests;

#[cfg(test)]
mod event_support_tests;

#[cfg(test)]
mod system_survey_tests;

#[cfg(test)]
mod ranks_tests;

#[cfg(test)]
mod community_goals_tests;

#[cfg(test)]
mod powerplay_tests;

#[cfg(test)]
mod vouchers_tests;

#[cfg(test)]
mod crime_debts_tests;

#[cfg(test)]
mod trades_tests;

mod admin;
pub use admin::run_admin;

mod audit;
mod body_scans;
pub use audit::run_audit;
