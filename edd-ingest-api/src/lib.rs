//! Private journal service composition. The binary only owns the Tokio runtime.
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
mod companion;
mod construction;
mod construction_haul;
pub use construction::Query as ConstructionQuery;
mod community_goals;
mod config;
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
