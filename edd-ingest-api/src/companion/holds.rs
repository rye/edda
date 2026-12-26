//! What the ship's hold and the ship locker contain, from the latest captured
//! `Cargo.json` and `ShipLocker.json`.
use super::{Files, load, no_store};
use crate::failure::{FailureKind, fail};
use crate::routes::HttpError;
use axum::{
	Json, Router,
	extract::{RawQuery, State},
	http::{HeaderMap, StatusCode},
	routing::get,
};
use edd_galaxy_model::catalog::{COMMODITIES, ONFOOT_MATERIALS};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) fn router(prefix: &str, files: Files) -> Router {
	Router::new()
		.route(&format!("{prefix}/cargo"), get(cargo))
		.route(&format!("{prefix}/ship-locker"), get(ship_locker))
		.layer(axum::middleware::map_response(no_store))
		.with_state(files)
}

async fn cargo(
	State(files): State<Files>,
	headers: HeaderMap,
	RawQuery(query): RawQuery,
) -> Result<Json<Value>, HttpError> {
	reader(&files, &headers)?;
	if query.is_some() {
		return Err(fail(FailureKind::Invalid, "invalid_cargo_query").into());
	}
	read(files, "Cargo.json", cargo_view).await
}

async fn ship_locker(
	State(files): State<Files>,
	headers: HeaderMap,
	RawQuery(query): RawQuery,
) -> Result<Json<Value>, HttpError> {
	reader(&files, &headers)?;
	if query.is_some() {
		return Err(fail(FailureKind::Invalid, "invalid_ship_locker_query").into());
	}
	read(files, "ShipLocker.json", locker_view).await
}

fn reader(files: &Files, headers: &HeaderMap) -> Result<(), HttpError> {
	if !files.credentials.reader.authorizes(headers) {
		return Err((
			StatusCode::UNAUTHORIZED,
			Json(json!({"error": "unauthorized"})),
		));
	}
	Ok(())
}

/// `view` gets `None` when the file was never captured.
async fn read(
	files: Files,
	name: &'static str,
	view: fn(Option<&Value>) -> Value,
) -> Result<Json<Value>, HttpError> {
	let permit = Arc::clone(&files.reads)
		.try_acquire_owned()
		.map_err(|_busy| fail(FailureKind::Busy, "companion_reads_busy"))?;
	let code = "companion_storage_unavailable";
	let stored = tokio::task::spawn_blocking(move || {
		let _permit = permit;
		let _lock = files
			.lock
			.lock()
			.map_err(|_poisoned| fail(FailureKind::Unavailable, code))?;
		let path = files.root.join(name);
		if !path.exists() {
			return Ok(None);
		}
		load(&path)
			.map(Some)
			.map_err(|error| crate::failure::unavailable(code, error))
	})
	.await
	.map_err(|error| crate::failure::unavailable(code, error))??;
	Ok(Json(view(stored.as_ref())))
}

/// The file that the game wrote, and when. `Null` content is unreadable.
fn file(stored: Option<&Value>, event: &str) -> (Value, Value) {
	let Some(stored) = stored else {
		return (Value::Null, json!({"status": "not_captured"}));
	};
	let snapshot = &stored["snapshot"];
	let content = snapshot["content"]
		.as_str()
		.and_then(|content| serde_json::from_str::<Value>(content).ok())
		.filter(|content| content["event"] == event)
		.unwrap_or_default();
	let file = json!({
		"status": if content.is_null() { "unreadable" } else { "captured" },
		"written_at": content["timestamp"].as_str(),
		"captured_at_unix": snapshot["captured_at_unix"],
		"received_at_unix": stored["received_at_unix"],
	});
	(content, file)
}

/// The symbol, and the name that the file or else the catalog gives it.
fn identity(row: &Value) -> Option<(String, Option<&str>)> {
	let symbol = row["Name"].as_str().filter(|name| !name.is_empty())?;
	Some((symbol.to_ascii_lowercase(), row["Name_Localised"].as_str()))
}

/// The mission that an item belongs to. The game writes the largest number for none.
fn mission(row: &Value) -> Option<u64> {
	row["MissionID"].as_u64().filter(|id| *id != u64::MAX)
}

/// The usable rows, and how many were not. `None` without a list.
fn rows<'a, T>(list: &'a Value, read: impl Fn(&'a Value) -> Option<T>) -> (Option<Vec<T>>, usize) {
	let Some(list) = list.as_array() else {
		return (None, 0);
	};
	let rows: Vec<T> = list.iter().filter_map(read).collect();
	let unreadable = list.len() - rows.len();
	(Some(rows), unreadable)
}

fn cargo_view(stored: Option<&Value>) -> Value {
	let (content, file) = file(stored, "Cargo");
	let (items, unreadable) = rows(&content["Inventory"], |row| {
		let (symbol, stated) = identity(row)?;
		let known = COMMODITIES
			.iter()
			.find(|item| item.symbol.eq_ignore_ascii_case(&symbol));
		Some(json!({
			"symbol": symbol,
			"name": stated.or_else(|| known?.name),
			"category": known.and_then(|item| item.category),
			"count": row["Count"].as_u64()?,
			"stolen": row["Stolen"].as_u64(),
			"mission_id": mission(row).map(|id| id.to_string()),
		}))
	});
	json!({
		"schema_version": 1,
		"file": file,
		"vessel": content["Vessel"].as_str(),
		"total_count": content["Count"].as_u64(),
		"items": items,
		"unreadable_rows": unreadable,
		"caveat": "The hold as the game last wrote it to Cargo.json. vessel is the game's word: while it is SRV, the file lists the SRV's cargo and says nothing about the ship's. items null is unknown; an empty list is an empty hold. A commodity has one row for each mission it belongs to. category is null for a commodity that the catalog lacks. written_at is the game's time.",
	})
}

/// The lists of `ShipLocker.json`, and their names in the answer.
const LISTS: [(&str, &str); 4] = [
	("items", "Items"),
	("components", "Components"),
	("consumables", "Consumables"),
	("data", "Data"),
];

fn locker_view(stored: Option<&Value>) -> Value {
	let (content, file) = file(stored, "ShipLocker");
	let mut unreadable_rows = 0;
	let categories: serde_json::Map<_, _> = LISTS
		.into_iter()
		.map(|(name, list)| {
			let (rows, unreadable) = rows(&content[list], |row| {
				let (symbol, stated) = identity(row)?;
				Some(Held {
					key: (symbol, mission(row)),
					name: stated,
					count: row["Count"].as_u64()?,
				})
			});
			unreadable_rows += unreadable;
			(name.to_owned(), json!(rows.map(together)))
		})
		.collect();
	json!({
		"schema_version": 1,
		"file": file,
		"categories": categories,
		"unreadable_rows": unreadable_rows,
		"caveat": "The ship locker as the game last wrote it to ShipLocker.json, without the backpack. A category that is null is unknown; an empty list is empty. An item has one row, and one more for each mission it belongs to; the game's separate rows for the commanders it was taken from are added up. written_at is the game's time.",
	})
}

/// One row of the file. The mission is a part of what an item is.
struct Held<'a> {
	key: (String, Option<u64>),
	name: Option<&'a str>,
	count: u64,
}

/// The game lists an item once for each commander it came from. Their IDs are
/// private, so the counts are added up.
fn together(rows: Vec<Held<'_>>) -> Vec<Value> {
	let mut items = BTreeMap::new();
	for Held { key, name, count } in rows {
		let item = items.entry(key).or_insert((None, 0_u64));
		item.0 = item.0.or(name);
		item.1 = item.1.saturating_add(count);
	}
	items
		.into_iter()
		.map(|((symbol, mission_id), (stated, count))| {
			let known = ONFOOT_MATERIALS
				.iter()
				.find(|item| item.symbol.eq_ignore_ascii_case(&symbol));
			json!({
				"symbol": symbol,
				"name": stated.or_else(|| known?.name),
				"count": count,
				"mission_id": mission_id.map(|id| id.to_string()),
			})
		})
		.collect()
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;

	fn stored(content: &str) -> Value {
		json!({"snapshot": {"captured_at_unix": 7, "content": content}, "received_at_unix": 9})
	}

	/// The views of these files, for the dashboard's fixtures.
	pub(crate) fn views(cargo: Option<&Value>, locker: Option<&Value>) -> (Value, Value) {
		let file = |content: Option<&Value>| content.map(|content| stored(&content.to_string()));
		(
			cargo_view(file(cargo).as_ref()),
			locker_view(file(locker).as_ref()),
		)
	}

	#[test]
	fn a_missing_or_unreadable_file_is_unknown_and_an_empty_one_is_empty() {
		let view = cargo_view(None);
		assert_eq!(view["file"], json!({"status": "not_captured"}));
		assert!(view["items"].is_null() && view["total_count"].is_null());
		assert!(locker_view(None)["categories"]["data"].is_null());
		for content in ["{\"event\":", "[]", "{\"event\":\"Status\"}"] {
			let view = cargo_view(Some(&stored(content)));
			assert_eq!(view["file"]["status"], "unreadable", "{content}");
			assert!(view["items"].is_null());
		}
		let empty = json!({"event":"Cargo","Vessel":"Ship","Count":0,"Inventory":[]});
		let view = cargo_view(Some(&stored(&empty.to_string())));
		assert_eq!(view["items"], json!([]));
		assert_eq!(view["total_count"], 0);
	}

	#[test]
	fn cargo_keeps_its_missions_and_names() {
		let content = json!({"timestamp":"2026-01-01T00:00:00Z","event":"Cargo","Vessel":"SRV","Count":5,"Inventory":[
			{"Name":"gold","Count":2,"Stolen":1},
			{"Name":"Platinum","Name_Localised":"Stated Name","MissionID":u64::MAX - 1,"Count":3,"Stolen":0},
			{"Name":"newthing","MissionID":u64::MAX,"Count":1},
			{"Name":"gold","Count":-1},
		]});
		let view = cargo_view(Some(&stored(&content.to_string())));
		assert_eq!(view["vessel"], "SRV");
		assert_eq!(
			view["file"],
			json!({"status":"captured","written_at":"2026-01-01T00:00:00Z","captured_at_unix":7,"received_at_unix":9})
		);
		assert_eq!(view["unreadable_rows"], 1);
		assert_eq!(
			view["items"],
			json!([
				{"symbol":"gold","name":"Gold","category":"Metals","count":2,"stolen":1,"mission_id":null},
				{"symbol":"platinum","name":"Stated Name","category":"Metals","count":3,"stolen":0,"mission_id":(u64::MAX - 1).to_string()},
				{"symbol":"newthing","name":null,"category":null,"count":1,"stolen":null,"mission_id":null},
			])
		);
	}

	#[test]
	fn the_locker_adds_up_owners_and_never_names_them() {
		let content = json!({"event":"ShipLocker","Items":[],"Components":[
			{"Name":"graphene","OwnerID":0,"Count":4},
			{"Name":"graphene","OwnerID":987_654,"MissionID":u64::MAX,"Count":3},
			{"Name":"graphene","OwnerID":0,"MissionID":5,"Count":1},
		],"Consumables":[{"Name":"healthpack","Name_Localised":"Medkit","OwnerID":0,"Count":"two"}]});
		let view = locker_view(Some(&stored(&content.to_string())));
		assert_eq!(
			view["categories"],
			json!({
				"items": [],
				"components": [
					{"symbol":"graphene","name":"Graphene","count":7,"mission_id":null},
					{"symbol":"graphene","name":"Graphene","count":1,"mission_id":"5"},
				],
				"consumables": [],
				"data": null,
			})
		);
		assert_eq!(view["unreadable_rows"], 1);
		assert!(!view.to_string().contains("987654"));
	}

	/// The routes themselves, without the check that a commander's router adds.
	#[tokio::test]
	async fn only_the_reader_gets_an_answer() {
		use crate::{Credential, Credentials};
		use axum::{body::Body, http::Request};
		use tower::ServiceExt;

		const COLLECTOR: &str = "synthetic-collector-audience-token";
		const READER: &str = "synthetic-reader-audience-token";
		const DASHBOARD: &str = "synthetic-dashboard-audience-token";
		let root = std::env::temp_dir().join(format!("edd-holds-{}", uuid::Uuid::new_v4()));
		let credentials = Credentials::new(COLLECTOR, READER, None, false).unwrap();
		let files =
			super::super::open_files(root.clone(), credentials, "synthetic".into()).unwrap();
		let companion = super::super::Companion {
			routes: router("/v1/commander", files.clone()),
			files,
		};
		let dashboard = companion.dashboard(Credential::new(DASHBOARD));
		for (router, prefix, own) in [
			(&companion.routes, "/v1/commander", READER),
			(&dashboard, "/v1/dashboard/commander", DASHBOARD),
		] {
			for path in ["cargo", "ship-locker", "cargo?limit=1"] {
				for token in ["", COLLECTOR, READER, DASHBOARD] {
					let request = Request::get(format!("{prefix}/{path}"))
						.header("authorization", format!("Bearer {token}"))
						.body(Body::empty())
						.unwrap();
					let status = router.clone().oneshot(request).await.unwrap().status();
					let expected = match (token == own, path.contains('?')) {
						(false, _) => StatusCode::UNAUTHORIZED,
						(true, true) => StatusCode::BAD_REQUEST,
						(true, false) => StatusCode::OK,
					};
					assert_eq!(status, expected, "{prefix}/{path} {token}");
				}
			}
		}
		let _ = std::fs::remove_dir_all(root);
	}
}
