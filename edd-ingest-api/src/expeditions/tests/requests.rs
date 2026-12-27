//! The routes, without a catalog.
use super::*;
use crate::{
	commanders::HEADER,
	plotted_routes::baselines::tests::{plotted, snapshot},
	tests::{Temp, batch, query_test_app, rec},
};
use axum::{
	body::{Body, to_bytes},
	http::Request,
};
use tower::ServiceExt;

pub(super) const READER: &str = "synthetic-reader-audience-token";
const COLLECTOR: &str = "synthetic-collector-audience-token";
const PATH: &str = "/v1/dashboard/commander/expeditions";

/// The server of one commander, on files that outlive it.
pub(super) struct Server {
	pub(super) app: App,
	pub(super) own: Own,
	router: Router,
}

impl Server {
	pub(super) fn open(temp: &Temp, galaxy: Option<GalaxyReader>) -> Self {
		let app = query_test_app(temp);
		let companion = crate::companion::routes(temp.0.join("companion"), &app, galaxy).unwrap();
		let router = companion
			.routes
			.clone()
			.merge(companion.dashboard(app.credentials.reader));
		Self {
			own: companion.expeditions().clone(),
			app,
			router,
		}
	}

	/// Appends events to the journal.
	pub(super) fn play(&self, events: &[Value]) {
		let mut store = self.app.store.lock().unwrap();
		let records = events
			.iter()
			.zip(store.received_through + 1..)
			.map(|(event, sequence)| rec(sequence, &event.to_string()))
			.collect();
		store.ingest(batch(records)).unwrap();
	}

	async fn send(&self, request: Request<Body>) -> (StatusCode, Value) {
		let response = self.router.clone().oneshot(request).await.unwrap();
		assert!(response.headers().get(HEADER).is_none());
		assert_eq!(response.headers()["cache-control"], "no-store");
		let status = response.status();
		let body = to_bytes(response.into_body(), 4 * 1024 * 1024)
			.await
			.unwrap();
		(status, serde_json::from_slice(&body).unwrap_or_default())
	}

	pub(super) async fn plot(&self, at: DateTime<Utc>, addresses: &[u64]) {
		let content = plotted(&at.to_rfc3339(), addresses);
		let body = serde_json::to_vec(&snapshot(&content, crate::now())).unwrap();
		let request = Request::post("/v1/collector/files")
			.header("authorization", format!("Bearer {COLLECTOR}"))
			.header("content-type", "application/json")
			.body(Body::from(body))
			.unwrap();
		let status = self.router.clone().oneshot(request).await.unwrap().status();
		assert_eq!(status, StatusCode::OK);
	}

	pub(super) async fn get(&self, query: &str) -> (StatusCode, Value) {
		self.send(
			Request::get(format!("{PATH}{query}"))
				.header("authorization", format!("Bearer {READER}"))
				.body(Body::empty())
				.unwrap(),
		)
		.await
	}

	pub(super) async fn change(&self, change: &Value) -> (StatusCode, Value) {
		self.send(
			Request::post(PATH)
				.header("authorization", format!("Bearer {READER}"))
				.header("content-type", "application/json")
				.body(change.to_string().into())
				.unwrap(),
		)
		.await
	}

	/// The trip that goes on.
	pub(super) async fn trip(&self) -> Value {
		let (status, answer) = self.get("").await;
		assert_eq!(status, StatusCode::OK);
		answer["selected"].clone()
	}
}

pub(super) fn plan(stops: &[(&str, u64)]) -> Value {
	let stops: Vec<_> = stops
		.iter()
		.map(|(kind, address)| {
			json!({"kind": kind, "address": address.to_string(), "name": format!("Synthetic {address}"),
				"position_ly": [1.0, 2.0, 3.0], "note": "a synthetic reason"})
		})
		.collect();
	json!({"action": "start", "stops": stops})
}

/// An event some seconds from now.
pub(super) fn soon(seconds: i64, event: Value) -> Value {
	super::event(now() - START + seconds, event)
}

fn statuses(trip: &Value) -> Vec<&str> {
	let stops = trip["stops"].as_array().unwrap().iter();
	stops.map(|stop| stop["status"].as_str().unwrap()).collect()
}

const FIRST: i64 = 101;
const SECOND: i64 = 102;
const THIRD: i64 = 103;
const HOME: i64 = 100;

fn place(kind: &str, address: i64) -> (&str, u64) {
	(kind, address.unsigned_abs())
}

#[tokio::test]
async fn a_trip_goes_on_after_a_restart_and_keeps_its_plan_when_it_is_plotted_again() {
	let temp = Temp::new();
	let server = Server::open(&temp, None);
	assert_eq!(server.trip().await, Value::Null);
	server.play(&[soon(-900, jump(0, HOME))]);
	server.play(&[soon(-800, scan(0, FIRST, 9))]);
	let stops = [
		place("lead", FIRST),
		place("fuel", SECOND),
		place("lead", THIRD),
		place("return", HOME),
	];
	let (status, answer) = server.change(&plan(&stops)).await;
	assert_eq!(status, StatusCode::OK);
	let started = answer["selected"].clone();
	assert_eq!(statuses(&started), ["planned"; 4]);
	assert_eq!(started["baseline"]["status"], "not_configured");
	assert_eq!(started["progress"]["remaining"], 4);
	// Another one can't start meanwhile.
	let (status, refused) = server.change(&plan(&stops)).await;
	assert_eq!(status, StatusCode::CONFLICT);
	assert_eq!(refused, json!({"error": "expedition_active"}));

	// Plotted, and not yet there.
	let route = [HOME, FIRST, SECOND, THIRD].map(i64::unsigned_abs);
	server.plot(Utc::now(), &route).await;
	let trip = server.trip().await;
	assert_eq!(
		statuses(&trip),
		["plotted", "plotted", "plotted", "planned"]
	);
	assert_eq!(trip["on_plan"]["observed"]["systems_visited"], 1);
	assert_eq!(trip["on_plan"]["observed"]["arrivals"], 0);

	server.play(&[
		soon(1, jump(0, FIRST)),
		soon(2, honk(0, FIRST, 2)),
		soon(3, scan(0, FIRST, 1)),
		soon(4, jump(0, THIRD)),
	]);
	let trip = server.trip().await;
	assert_eq!(statuses(&trip), ["honked", "plotted", "visited", "planned"]);
	assert_eq!(trip["stops"][1]["is_passed"], true);
	assert_eq!(trip["progress"]["passed"], 1);
	assert_eq!(trip["stops"][0]["observed"]["bodies_found"], 1);
	assert_eq!(trip["stops"][0]["observed"]["bodies_not_found"], 1);
	// Without a check nothing is credited.
	let changes = trip["on_plan"]["changes"].as_array().unwrap();
	assert_ne!(changes.len(), 0);
	assert!(
		changes
			.iter()
			.all(|change| change["reason"] == "no_baseline")
	);

	let id = trip["id"].as_str().unwrap().to_owned();
	let skip = |skipped| json!({"action": "skip", "expedition": id, "stop": 1, "skipped": skipped});
	let (_, skipped) = server.change(&skip(true)).await;
	assert_eq!(
		skipped["selected"]["progress"],
		json!({"stops": 4, "done": 0, "skipped": 1, "passed": 1, "remaining": 3})
	);

	// Another route replaces the first one, and the server starts again.
	server
		.plot(
			Utc::now() + chrono::TimeDelta::seconds(1),
			&[THIRD, FIRST].map(i64::unsigned_abs),
		)
		.await;
	let before = server.trip().await;
	drop(server);
	let server = Server::open(&temp, None);
	assert_eq!(server.trip().await, before);
	assert_eq!(statuses(&before)[1], "plotted");
	assert_eq!(before["stops"][1]["is_skipped"], true);

	let finish = json!({"action": "finish", "expedition": id});
	let (status, finished) = server.change(&finish).await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(finished["selected"]["is_active"], false);
	assert_eq!(server.change(&finish).await.0, StatusCode::CONFLICT);
	assert_eq!(server.trip().await, Value::Null);
	// What comes after the end doesn't count, until the trip is resumed.
	server.play(&[soon(120, jump(0, SECOND))]);
	let (_, later) = server.get(&format!("?expedition={id}")).await;
	assert_eq!(later["selected"]["stops"], finished["selected"]["stops"]);
	assert_eq!(later["selected"]["jumps"], 2);
	let resume = json!({"action": "resume", "expedition": id});
	let (_, resumed) = server.change(&resume).await;
	assert_eq!(resumed["selected"]["parts"].as_array().unwrap().len(), 2);
	assert_eq!(
		resumed["selected"]["stops"][1]["observed"]["began_here"],
		true
	);
	assert_eq!(server.change(&resume).await.0, StatusCode::CONFLICT);
	let delete = json!({"action": "delete", "expedition": id});
	let (_, empty) = server.change(&delete).await;
	assert_eq!(
		(&empty["expeditions"], &empty["selected"]),
		(&json!([]), &Value::Null)
	);
	assert_eq!(
		server.get(&format!("?expedition={id}")).await.0,
		StatusCode::NOT_FOUND
	);
	assert_eq!(server.change(&delete).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_totals_are_the_sum_of_the_systems() {
	let temp = Temp::new();
	let server = Server::open(&temp, None);
	server.play(&[soon(-900, jump(0, HOME))]);
	let stops = [
		place("lead", FIRST),
		place("lead", SECOND),
		place("return", FIRST),
	];
	server.change(&plan(&stops)).await;
	let mapped = json!({"event": "SAAScanComplete", "SystemAddress": FIRST, "BodyID": 1, "BodyName": "Synthetic 1"});
	server.play(&[
		soon(1, jump(0, FIRST)),
		soon(2, honk(0, FIRST, 2)),
		soon(3, scan(0, FIRST, 1)),
		soon(4, jump(0, THIRD)),
		// Late, from the system before.
		soon(4, scan(0, FIRST, 2)),
		soon(5, honk(0, THIRD, 9)),
		soon(6, jump(0, FIRST)),
		soon(7, mapped),
	]);
	let trip = server.trip().await;
	assert_eq!(statuses(&trip), ["surveyed", "planned", "surveyed"]);
	let sum = &trip["on_plan"]["observed"];
	// The first system is two stops, and counts once.
	assert_eq!(sum["systems_visited"], 1);
	assert_eq!(sum["arrivals"], 2);
	for key in [
		"bodies_found",
		"planets",
		"planets_mapped",
		"game_undiscovered",
		"game_unmapped",
	] {
		assert_eq!(sum[key], trip["stops"][0]["observed"][key], "{key}");
	}
	assert_eq!(
		(&sum["planets"], &sum["planets_mapped"]),
		(&json!(2), &json!(1))
	);
	assert_eq!(trip["elsewhere"]["observed"]["systems_honked"], 1);
	assert_eq!(trip["elsewhere"]["observed"]["systems_visited"], 2);
	assert_eq!(trip["jumps"], 3);
	assert_eq!(
		trip["progress"],
		json!({"stops": 3, "done": 2, "skipped": 0, "passed": 1, "remaining": 1})
	);
	// A gap makes all of it uncertain.
	assert_eq!(trip["journal"]["may_be_incomplete"], false);
	let ingest = |sequence, line: &str| {
		let mut store = server.app.store.lock().unwrap();
		store.ingest(batch(vec![rec(sequence, line)])).unwrap();
	};
	ingest(11, &soon(9, jump(0, SECOND)).to_string());
	let gap = server.trip().await;
	assert_eq!(
		(&gap["journal"]["may_be_incomplete"], &gap["jumps"]),
		(&json!(true), &json!(3))
	);
	// The missing record was torn, and what waited for it counts now.
	ingest(10, r#"{"event":"Sca"#);
	let torn = server.trip().await;
	assert_eq!(torn["journal"]["is_behind"], false);
	assert_eq!(
		(&torn["journal"]["lost_records"], &torn["jumps"]),
		(&json!(1), &json!(4))
	);
	assert_eq!(torn["stops"][0]["observed"]["may_be_outdated"], true);
}

#[tokio::test]
async fn each_commander_and_audience_has_trips_of_its_own() {
	let (first, second) = (Temp::new(), Temp::new());
	let (one, two) = (Server::open(&first, None), Server::open(&second, None));
	let (_, answer) = one.change(&plan(&[place("lead", FIRST)])).await;
	let id = answer["selected"]["id"].as_str().unwrap();
	let (_, other) = two.get("").await;
	assert_eq!(
		(&other["expeditions"], &other["selected"]),
		(&json!([]), &Value::Null)
	);
	assert_eq!(
		two.get(&format!("?expedition={id}")).await.0,
		StatusCode::NOT_FOUND
	);
	let finish = json!({"action": "finish", "expedition": id});
	assert_eq!(two.change(&finish).await.0, StatusCode::NOT_FOUND);
	assert!(!second.0.join("companion").join(EXPEDITIONS_FILE).exists());
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let file = first.0.join("companion").join(EXPEDITIONS_FILE);
		let mode = file.metadata().unwrap().permissions().mode();
		assert_eq!(mode & 0o077, 0);
	}
	let ask = |method: &str, path: &str, token: &str, kind: &str, body: &Value| {
		Request::builder()
			.method(method)
			.uri(path)
			.header("authorization", format!("Bearer {token}"))
			.header("content-type", kind)
			.body(body.to_string().into())
			.unwrap()
	};
	let json = "application/json";
	for token in [
		COLLECTOR,
		"synthetic-interest-audience-token",
		"unrecognized",
	] {
		for method in ["GET", "POST"] {
			let (status, body) = one.send(ask(method, PATH, token, json, &finish)).await;
			assert_eq!(status, StatusCode::UNAUTHORIZED);
			assert!(!body.to_string().contains(id));
		}
	}
	// A form can't change anything, and neither can the reader's own prefix.
	let form = ask("POST", PATH, READER, "text/plain", &finish);
	assert_eq!(one.send(form).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
	let reads = "/v1/commander/expeditions";
	let shown = one
		.send(ask("GET", reads, READER, json, &Value::Null))
		.await;
	assert_eq!(shown.1["selected"]["id"], id);
	let refused = one
		.router
		.clone()
		.oneshot(ask("POST", reads, READER, json, &finish));
	assert_eq!(
		refused.await.unwrap().status(),
		StatusCode::METHOD_NOT_ALLOWED
	);
	assert_eq!(one.trip().await["is_active"], true);
}

#[tokio::test]
async fn a_change_that_makes_no_sense_changes_nothing() {
	let temp = Temp::new();
	let server = Server::open(&temp, None);
	let stop = |change: fn(&mut Value)| {
		let mut plan = plan(&[place("lead", FIRST)]);
		change(&mut plan["stops"][0]);
		plan
	};
	let invalid = [
		json!({"action": "start", "stops": []}),
		json!({"action": "burn"}),
		json!([]),
		plan(&[place("lead", FIRST); MAX_EXPEDITION_STOPS + 1]),
		stop(|stop| stop["address"] = json!(FIRST)),
		stop(|stop| stop["address"] = json!("-1")),
		stop(|stop| stop["name"] = json!("")),
		stop(|stop| stop["note"] = json!("x".repeat(513))),
		stop(|stop| stop["position_ly"] = json!([1, 2])),
		stop(|stop| stop["skipped"] = json!(true)),
		json!({"action": "start"}),
		json!({"action": "start", "aim": "plunder"}),
		json!({"action": "start", "aim": "free", "keep": true}),
		json!({"action": "change_aim", "expedition": "any"}),
		json!({"action": "change_aim", "aim": "free"}),
		json!({"action": "add_stops", "expedition": "any", "stops": []}),
		json!({"action": "finish", "expedition": "any", "aim": "free"}),
	];
	for change in &invalid {
		let (status, body) = server.change(change).await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{change}");
		assert_eq!(body, json!({"error": "invalid_expedition_change"}));
	}
	assert!(!temp.0.join("companion").join(EXPEDITIONS_FILE).exists());
	for query in [
		"?expedition=",
		"?offset=1",
		&format!("?expedition={}", "x".repeat(65)),
	] {
		let (status, _) = server.get(query).await;
		assert!(status.is_client_error(), "{query}");
	}
	// An address that no catalog has, and a place without one.
	let odd = json!({"action": "start", "stops": [
		{"kind": "lead", "address": u64::MAX.to_string(), "name": "Synthetic", "position_ly": [0, 0, 0]},
		{"kind": "return", "name": "Synthetic start", "position_ly": [0, 0, 0]},
	]});
	let (_, answer) = server.change(&odd).await;
	assert_eq!(
		answer["selected"]["stops"][0]["address"],
		u64::MAX.to_string()
	);
	assert_eq!(statuses(&answer["selected"]), ["planned", "untracked"]);
	let id = answer["selected"]["id"].clone();
	let far = json!({"action": "skip", "expedition": id, "stop": 2, "skipped": true});
	assert_eq!(server.change(&far).await.0, StatusCode::BAD_REQUEST);

	// A file that something else broke is never replaced.
	let file = temp.0.join("companion").join(EXPEDITIONS_FILE);
	std::fs::write(&file, "{\"expeditions\":[{}]}").unwrap();
	let (status, body) = server.change(&plan(&[place("lead", FIRST)])).await;
	assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
	assert_eq!(body, json!({"error": "expeditions_unavailable"}));
	assert_eq!(std::fs::read(&file).unwrap(), b"{\"expeditions\":[{}]}");
	// Routes are still captured.
	server.plot(Utc::now(), &[1, 2]).await;
}

#[test]
fn the_oldest_finished_trips_make_room() {
	let temp = Temp::new();
	std::fs::create_dir_all(&temp.0).unwrap();
	let mut kept = Expeditions::default();
	let position = Position::at(5, 5, false);
	for number in 0..=MAX_EXPEDITIONS {
		let stops = vec![stop(StopKind::Lead, FIRST)];
		let id = start(&mut kept, Aim::Survey, stops, &[], START, position)
			.unwrap()
			.unwrap();
		if number < MAX_EXPEDITIONS {
			alter(
				&mut kept,
				id,
				Action::Finish,
				START + 1,
				&BodyScans::default(),
				position,
			)
			.unwrap();
		}
		save(&temp.0, &mut kept).unwrap();
	}
	let again = load(&temp.0).unwrap();
	assert_eq!(again.expeditions.len(), MAX_EXPEDITIONS);
	assert!(again.expeditions.last().unwrap().is_active());
	// The clock went back, and the end still comes after the start.
	let id = again.expeditions.last().unwrap().id.clone();
	alter(
		&mut kept,
		id,
		Action::Finish,
		1,
		&BodyScans::default(),
		position,
	)
	.unwrap();
	assert_eq!(kept.expeditions.last().unwrap().ended_at(), Some(START));
}

fn change_aim(trip: &Value, aim: &str, stops: &Value, keep: bool) -> Value {
	json!({"action": "change_aim", "expedition": trip["id"], "aim": aim, "stops": stops, "keep": keep})
}

#[tokio::test]
async fn a_trip_without_a_plan_records_the_way_and_takes_stops_on_it() {
	let temp = Temp::new();
	let server = Server::open(&temp, None);
	server.play(&[soon(-900, jump(0, HOME))]);
	let (status, answer) = server
		.change(&json!({"action": "start", "aim": "free"}))
		.await;
	assert_eq!(status, StatusCode::OK);
	let trip = &answer["selected"];
	assert_eq!(
		(&trip["stops"], &trip["legs"][0]["aim"]),
		(&json!([]), &json!("free"))
	);
	assert_eq!(trip["place"]["address"], HOME.to_string());
	server.play(&[
		soon(1, jump(0, FIRST)),
		soon(2, honk(0, FIRST, 1)),
		soon(3, jump(0, SECOND)),
	]);
	let id = &trip["id"];
	let add = |stops: &[(&str, u64)], next: bool| json!({"action": "add_stops", "expedition": id, "stops": plan(stops)["stops"], "next": next});
	// Been there, but not since it became a stop.
	server
		.change(&add(
			&[place("waypoint", FIRST), place("fuel", SECOND)],
			false,
		))
		.await;
	let (_, trip) = server.change(&add(&[place("lead", THIRD)], true)).await;
	assert_eq!(
		statuses(&trip["selected"]),
		["planned", "planned", "visited"]
	);
	assert_eq!(trip["selected"]["progress"]["remaining"], 2);
	server.play(&[soon(4, jump(0, FIRST))]);
	let trip = server.trip().await;
	assert_eq!(statuses(&trip), ["planned", "honked", "visited"]);
	assert_eq!(trip["stops"][1]["is_done"], true);
	let (status, trail) = server.get("/trail").await;
	assert_eq!(status, StatusCode::OK);
	let steps = trail["steps"].as_array().unwrap().iter();
	let way: Vec<_> = steps
		.map(|step| step["address"].as_str().unwrap().to_owned())
		.collect();
	assert_eq!(
		way,
		[HOME, FIRST, SECOND, FIRST].map(|address| address.to_string())
	);
	let (status, _) = server.get("/trail?expedition=unknown").await;
	assert_eq!(status, StatusCode::NOT_FOUND);
	// A stop that is not the one that the page showed is never skipped.
	let skip = |name: &str| json!({"action": "skip", "expedition": id, "stop": 0, "name": name, "skipped": true});
	assert_eq!(
		server.change(&skip("Synthetic 101")).await,
		(StatusCode::CONFLICT, json!({"error": "expedition_changed"}))
	);
	assert_eq!(
		server.change(&skip("Synthetic 103")).await.0,
		StatusCode::OK
	);
}

#[tokio::test]
async fn a_new_aim_keeps_what_was_done_and_drops_or_keeps_the_rest() {
	let temp = Temp::new();
	let server = Server::open(&temp, None);
	server.play(&[soon(-900, jump(0, HOME))]);
	let stops = [
		place("lead", FIRST),
		place("lead", SECOND),
		place("return", HOME),
	];
	let (_, answer) = server.change(&plan(&stops)).await;
	let trip = &answer["selected"];
	assert_eq!(trip["legs"][0]["aim"], "survey");
	// An older program can still read this one.
	let file = temp.0.join("companion").join(EXPEDITIONS_FILE);
	let stored = || std::fs::read_to_string(&file).unwrap();
	assert!(!stored().contains("legs") && !stored().contains("added"));
	server.play(&[soon(1, jump(0, FIRST))]);
	let third = &plan(&[place("lead", THIRD)])["stops"];
	let (status, kept) = server
		.change(&change_aim(trip, "payday", third, true))
		.await;
	assert_eq!(status, StatusCode::OK);
	let kept = &kept["selected"];
	assert_eq!(
		kept["progress"]["remaining"], 4,
		"the first is not surveyed yet"
	);
	assert!(stored().contains("legs"));
	server.play(&[soon(2, jump(0, SECOND))]);
	let (_, new) = server
		.change(&change_aim(trip, "free", &json!([]), false))
		.await;
	let new = &new["selected"];
	assert_eq!(new["progress"]["remaining"], 0);
	let left_out: Vec<_> = new["stops"]
		.as_array()
		.unwrap()
		.iter()
		.map(|stop| stop["is_left_out"] == true)
		.collect();
	assert_eq!(left_out, [false, false, true, true]);
	assert_eq!(statuses(new), ["visited", "visited", "planned", "planned"]);
	let aims: Vec<_> = new["legs"]
		.as_array()
		.unwrap()
		.iter()
		.map(|leg| leg["aim"].clone())
		.collect();
	assert_eq!(aims, ["survey", "payday", "free"]);
	assert_eq!(new["expeditions"], Value::Null);

	let finish = json!({"action": "finish", "expedition": trip["id"]});
	server.change(&finish).await;
	let (status, refused) = server
		.change(&change_aim(trip, "payday", &json!([]), false))
		.await;
	assert_eq!(
		(status, refused),
		(
			StatusCode::CONFLICT,
			json!({"error": "expedition_finished"})
		)
	);
}

#[tokio::test]
async fn stops_that_were_left_out_make_room_and_a_full_trip_says_so() {
	let temp = Temp::new();
	let server = Server::open(&temp, None);
	server.play(&[soon(-900, jump(0, HOME))]);
	let many = |from: u64| -> Value {
		let stops: Vec<_> = (from..)
			.take(MAX_EXPEDITION_STOPS)
			.map(|address| ("lead", address))
			.collect();
		plan(&stops)
	};
	let (_, answer) = server.change(&many(1000)).await;
	let trip = &answer["selected"];
	server.play(&[soon(1, jump(0, 1000))]);
	let more =
		json!({"action": "add_stops", "expedition": trip["id"], "stops": many(5000)["stops"]});
	assert_eq!(
		server.change(&more).await,
		(StatusCode::CONFLICT, json!({"error": "expedition_full"}))
	);
	assert_eq!(server.trip().await["progress"]["stops"], 64);
	for from in [2000, 3000, 4000] {
		let (status, _) = server
			.change(&change_aim(trip, "payday", &many(from)["stops"], false))
			.await;
		assert_eq!(status, StatusCode::OK);
	}
	let trip = server.trip().await;
	assert_eq!(trip["stops"].as_array().unwrap().len(), 192);
	assert_eq!(
		trip["stops"][0]["status"], "visited",
		"what was reached stays"
	);
	assert_eq!(
		trip["legs"][0]["stops"],
		json!({"all": 64, "done": 0, "left_out": 63})
	);
	assert_eq!(
		trip["legs"][1]["stops"],
		json!({"all": 64, "done": 0, "left_out": 64})
	);
	assert_eq!(trip["progress"]["remaining"], 64);
}
