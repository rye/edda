use super::*;
use crate::{
	commanders::Commanders,
	database::GalaxyReader,
	galaxy::{
		Galaxy, api_routes, part, search_routes,
		test_routes::{READER, call, json_body, measured_routes, request},
	},
	search_metrics::SearchMetrics,
	tests::{Temp, query_test_app, typed_galaxy},
};
use axum::{Extension, Router, body::Body, http::Request};
use edd_galaxy_search::Ranked;
use edd_test_support::{IsolatedDatabase, IsolatedPostgres};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

const API: &str = "/v1/galaxy/search";
const DASHBOARD: &str = "/v1/dashboard/search/galaxy";
const LOGIN: &str = "continued_reader";
/// A walk begins no shell with less than 50 ms left, so this is enough for a few.
const SHORT: Duration = Duration::from_millis(80);

fn caller(credential: &str) -> Caller {
	let mut headers = HeaderMap::new();
	headers.insert(header::AUTHORIZATION, credential.parse().unwrap());
	Caller::new(&headers, None)
}

fn commander(id: &str) -> CommanderId {
	CommanderId::new(id).unwrap()
}

fn search(caller: Caller) -> Search {
	let near = Near::new([0.0; 3], 100.0, 5).unwrap();
	Search {
		caller,
		commander: None,
		kind: SearchKind::Systems,
		body: Bytes::from_static(br#"{"center": [0, 0, 0]}"#),
		context: json!({}),
		checkpoint: Checkpoint::new(near, 16.0, Vec::new()),
		version: DataVersion::default(),
		until: Instant::now() + LIFETIME,
		bytes: 10,
	}
}

fn refusal(answer: Result<Lease, Refusal>) -> Refusal {
	answer.err().expect("the search must not go on")
}

#[tokio::test]
async fn a_token_works_for_its_caller_alone() {
	let store = Continuations::default();
	let (own, other) = (caller("Bearer one"), caller("Bearer two"));
	let mut kept = search(own.clone());
	kept.commander = Some(commander("first"));
	let token = store.save(kept, 1).unwrap();
	assert_eq!(token.len(), 64);
	let first = commander("first");

	let mut tampered = token.clone();
	let last = if tampered.pop() == Some('0') {
		'1'
	} else {
		'0'
	};
	tampered.push(last);
	for wrong in [tampered.as_str(), "", &token[1..], &token.to_uppercase()] {
		if wrong != token {
			let answer = store.take(wrong, &own, Some(&first));
			assert_eq!(refusal(answer), Refusal::Gone, "{wrong}");
		}
	}
	// Somebody else learns nothing, and does not use it up.
	let answer = store.take(&token, &other, Some(&first));
	assert_eq!(refusal(answer), Refusal::Gone);
	for changed in [None, Some(&commander("second"))] {
		let answer = store.take(&token, &own, changed);
		assert_eq!(refusal(answer), Refusal::OtherCommander);
	}

	let lease = store.take(&token, &own, Some(&first)).unwrap();
	assert_eq!((lease.kind(), lease.steps), (SearchKind::Systems, 2));
	let again = store.take(&token, &own, Some(&first));
	assert_eq!(refusal(again), Refusal::Running);
	// The request failed or was given up. It counts all the same.
	drop(lease);
	let lease = store.take(&token, &own, Some(&first)).unwrap();
	assert_eq!(lease.steps, 3);
	lease.end();
	drop(lease);
	let used = store.take(&token, &own, Some(&first));
	assert_eq!(refusal(used), Refusal::Gone);
}

#[tokio::test]
async fn an_authorized_lease_builds_its_own_execution() {
	let store = Continuations::default();
	let own = caller("Bearer one");
	let token = store.save(search(own.clone()), 1).unwrap();
	let lease = store.take(&token, &own, None).unwrap();
	let mut step = Step::next(lease, own.clone());
	let mut resumed = execution(Some(&step));
	assert!(resumed.is_resumed());
	let mut ordinary = execution(None);
	assert!(!ordinary.is_resumed());
	assert!(ordinary.take_checkpoint().is_none());
	let first = Step::first(&store, own.clone(), None, SearchKind::Systems, Bytes::new());
	assert!(!execution(Some(&first)).is_resumed());
	// Constructing or dropping an execution cannot rotate or consume a token.
	// Without a completed walk there is no new checkpoint to offer.
	step.record(&mut resumed);
	assert!(step.left.is_none());
	assert_eq!(step.offer(&json!({})), unavailable("no_progress"));
	assert_eq!(refusal(store.take(&token, &own, None)), Refusal::Running);
	drop(step);
	assert_eq!(store.take(&token, &own, None).unwrap().steps, 3);
}

#[tokio::test]
async fn a_search_has_limits() {
	let own = caller("Bearer one");
	let store = Continuations::default();
	let token = store.save(search(own.clone()), 1).unwrap();
	for _ in 1..MOST_STEPS {
		drop(store.take(&token, &own, None).unwrap());
	}
	let spent = store.take(&token, &own, None);
	assert_eq!(refusal(spent), Refusal::WorkLimit);
	assert!(store.lock().is_empty());

	// Nobody has to ask for an expired search to go away.
	let mut brief = search(own.clone());
	brief.until = Instant::now() + Duration::from_millis(20);
	let token = store.save(brief, 1).unwrap();
	tokio::time::timeout(Duration::from_secs(10), async {
		while !store.lock().is_empty() {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
	})
	.await
	.unwrap();
	let expired = store.take(&token, &own, None);
	assert_eq!(refusal(expired), Refusal::Gone);

	let mut large = search(own.clone());
	large.bytes = MOST_BYTES + 1;
	assert_eq!(store.save(large, 1), Err("too_large"));
}

#[tokio::test]
async fn what_is_kept_is_bounded() {
	let store = Continuations::default();
	let own = caller("Bearer one");
	let begun = Instant::now();
	let tokens: Vec<_> = (0..MOST_PER_CALLER as u64)
		.map(|n| {
			let mut search = search(own.clone());
			search.until = begun + LIFETIME + Duration::from_secs(n);
			store.save(search, 1).unwrap()
		})
		.collect();
	// The oldest is in use, so the next one makes room.
	let running = store.take(&tokens[0], &own, None).unwrap();
	let mut later = search(own.clone());
	later.until = begun + LIFETIME * 2;
	store.save(later, 1).unwrap();
	assert_eq!(store.lock().len(), MOST_PER_CALLER);
	assert_eq!(refusal(store.take(&tokens[1], &own, None)), Refusal::Gone);
	drop(running);
	drop(store.take(&tokens[0], &own, None).unwrap());

	let kept = store.lock().len();
	for n in kept..MOST {
		let other = caller(&format!("Bearer other {n}"));
		store.save(search(other), 1).unwrap();
	}
	let more = search(caller("Bearer last"));
	assert_eq!(store.save(more, 1), Err("busy"));
	assert_eq!(store.lock().len(), MOST);

	let store = Continuations::default();
	for n in 0..MOST_BYTES_OF_ALL / MOST_BYTES {
		let mut large = search(caller(&format!("Bearer {n}")));
		large.bytes = MOST_BYTES;
		store.save(large, 1).unwrap();
	}
	let more = search(caller("Bearer last"));
	assert_eq!(store.save(more, 1), Err("busy"));
}

/// Goes on at a path, for a commander if one is named.
async fn go_on(router: &Router, path: &str, token: &Value) -> (StatusCode, Value) {
	let response = call(router, path, &json!({"token": token})).await;
	(response.status(), json_body(response).await)
}

#[tokio::test]
async fn a_refused_request_reads_nothing_and_uses_nothing_up() {
	let temp = Temp::new();
	let app = query_test_app(&temp);
	let galaxy = Galaxy::new(&app.into(), None, SearchMetrics::new());
	let store = galaxy.continuations.clone();
	let router = api_routes(&galaxy);
	let path = format!("{API}/{CONTINUE}");
	let mut kept = search(caller(&format!("Bearer {READER}")));
	kept.commander = Some(commander("synthetic"));
	let token = store.save(kept, 1).unwrap();

	let unauthorized = request(&path, "another-token", json!({"token": token}).to_string());
	let response = router.clone().oneshot(unauthorized).await.unwrap();
	assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
	for invalid in [
		json!({}),
		json!({"token": 1}),
		json!({"token": token, "filter": {}}),
	] {
		let response = call(&router, &path, &invalid).await;
		assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{invalid}");
	}
	let (status, answer) = go_on(&router, &path, &json!("0".repeat(64))).await;
	assert_eq!(status, StatusCode::GONE);
	assert_eq!(answer, json!({"error": "search_continuation_gone"}));
	let unknown = format!("{path}?commander=unknown");
	let (status, _) = go_on(&router, &unknown, &json!(token)).await;
	assert_eq!(status, StatusCode::NOT_FOUND);

	// This one is good, and there is no database. It can be sent again.
	for steps in [2, 3] {
		let (status, _) = go_on(&router, &path, &json!(token)).await;
		assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
		assert_eq!(store.lock().values().next().unwrap().steps, steps);
	}
}

#[tokio::test]
async fn a_kind_that_cannot_go_on_does_not_begin_again() {
	let app = query_test_app(&Temp::new());
	let galaxy = Galaxy::new(&app.into(), None, SearchMetrics::new());
	let router = api_routes(&galaxy);
	let path = format!("{API}/{CONTINUE}");
	for (kind, status, code) in [
		// Only a database is missing.
		(
			SearchKind::Systems,
			StatusCode::SERVICE_UNAVAILABLE,
			"typed_galaxy_unavailable",
		),
		(
			SearchKind::Trades,
			StatusCode::INTERNAL_SERVER_ERROR,
			"search_cannot_go_on",
		),
		(
			SearchKind::Changes,
			StatusCode::INTERNAL_SERVER_ERROR,
			"search_cannot_go_on",
		),
	] {
		let mut kept = search(caller(&format!("Bearer {READER}")));
		kept.commander = Some(commander("synthetic"));
		kept.kind = kind;
		let token = galaxy.continuations.save(kept, 1).unwrap();
		let answer = go_on(&router, &path, &json!(token)).await;
		assert_eq!(answer, (status, json!({"error": code})), "{kind}");
	}
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn a_search_ends_with_its_session() -> anyhow::Result<()> {
	use crate::accounts_tests::{ORIGIN, accounts, signed_in};
	let (database, accounts) = accounts().await?;
	let mut sessions = Vec::new();
	for (email, is_admin) in [("user@example.com", false), ("admin@example.com", true)] {
		let cookie = signed_in(&database, email, is_admin).await?;
		let mut headers = HeaderMap::new();
		headers.insert(header::COOKIE, cookie.parse()?);
		let session = accounts.authorize(&axum::http::Method::GET, &headers).await;
		let session = session.expect("a session");
		sessions.push((cookie, session.guard()));
	}
	let temp = Temp::new();
	let galaxy = Galaxy::new(&query_test_app(&temp).into(), None, SearchMetrics::new());
	let store = galaxy.continuations.clone();
	let routes = search_routes(&galaxy);
	// All sessions have the same credential behind the account check.
	let of = |session: usize| routes.clone().layer(Extension(sessions[session].1.clone()));
	let mut own = caller(&format!("Bearer {READER}"));
	own.session = Some(sessions[0].1.clone());
	let mut kept = search(own.clone());
	kept.commander = Some(commander("synthetic"));
	let token = json!(store.save(kept, 1).unwrap());

	let path = format!("{DASHBOARD}/{CONTINUE}");
	for stranger in [of(1), routes.clone()] {
		assert_eq!(go_on(&stranger, &path, &token).await.0, StatusCode::GONE);
	}
	// Only a database is missing.
	let (status, _) = go_on(&of(0), &path, &token).await;
	assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

	let sign_out = Request::post("/v1/account/sign-out")
		.header(header::COOKIE, &sessions[0].0)
		.header(header::ORIGIN, ORIGIN)
		.body(Body::empty())?;
	let answer = accounts.routes().oneshot(sign_out).await?;
	assert_eq!(answer.status(), StatusCode::NO_CONTENT);
	assert_eq!(go_on(&of(0), &path, &token).await.0, StatusCode::GONE);
	assert!(store.lock().is_empty(), "nothing is kept after a sign-out");
	Ok(())
}

struct Fixture {
	database: IsolatedDatabase,
	pool: sqlx::PgPool,
	galaxy: Galaxy,
	temp: Temp,
}

impl Fixture {
	/// Systems at the same few distances, so that many are tied. The farthest have
	/// the most people. The commander is at the center.
	async fn new(server: &IsolatedPostgres) -> anyhow::Result<Self> {
		let database = server.create_database().await?;
		let mut db = database.connect().await?;
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {LOGIN} LOGIN")))
			.execute(&mut db)
			.await?;
		let at = "2026-01-02T00:00:00Z";
		let places = [5.0, 16.0, 32.0, 250.0, 700.0, 1_500.0];
		let systems: Vec<_> = places
			.iter()
			.flat_map(|far| [(*far, 0.0), (0.0, *far), (-far, 0.0), (0.0, -far)])
			.zip(1_u64..)
			.map(|((x, z), n)| {
				json!({"id64": n, "name": format!("Star {n}"), "date": at, "population": n,
					"coords": {"x": x, "y": 0, "z": z},
					"stations": [{"id": 100 + n, "name": format!("Port {n}"), "type": "Coriolis Starport",
						"updateTime": at, "distanceToArrival": 50.0, "services": ["Dock"],
						"landingPads": {"small": 1, "medium": 2, "large": 3}}],
				})
			})
			.collect();
		typed_galaxy(&mut db, database.connect().await?, LOGIN, &systems).await?;
		sqlx::raw_sql("VACUUM ANALYZE").execute(&mut db).await?;
		// The end of a session drops its temporary tables, which is a transaction too.
		while sqlx::query_scalar(
			"SELECT count(*) > 1 FROM pg_stat_activity \
			WHERE backend_type = 'client backend'",
		)
		.fetch_one(&mut db)
		.await?
		{
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
		let options = database.options().username(LOGIN);
		let pool = PgPoolOptions::new()
			.max_connections(4)
			.connect_lazy_with(options.options([("default_transaction_read_only", "on")]));
		let temp = Temp::new();
		let commanders = Commanders::from(query_test_app(&temp));
		let reader = GalaxyReader::from(pool.clone());
		let galaxy = Galaxy::new(&commanders, Some(reader), SearchMetrics::new());
		Ok(Self {
			database,
			pool,
			galaxy,
			temp,
		})
	}

	/// The API routes, with this much time for one request.
	fn router(&self, time: Duration) -> Router {
		api_routes(&Galaxy {
			time,
			..self.galaxy.clone()
		})
	}

	/// Asks until a search has run out of time with something to go on from.
	async fn stopped(&self, kind: &str, query: &Value) -> Value {
		let path = format!("{API}/{kind}?resumable=true");
		for _ in 0..100 {
			let answer = json_body(call(&self.router(SHORT), &path, query).await).await;
			assert_eq!(answer["search_complete"], false, "{answer}");
			if answer["continuation"]["token"].is_string() {
				return answer;
			}
			assert_eq!(
				answer["continuation"],
				json!({"unavailable": "no_progress"})
			);
		}
		panic!("no shell was finished");
	}
}

/// What a search found, without what says how it went.
fn found(mut answer: Value) -> Value {
	answer.as_object_mut().unwrap().remove("continuation");
	answer
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_partial_search_goes_on_to_the_same_answer() -> anyhow::Result<()> {
	let mut server = IsolatedPostgres::start().await?;
	let fixture = Fixture::new(&server).await?;
	let path = format!("{API}/{CONTINUE}");
	let router = fixture.router(SHORT);
	for (kind, query) in [
		("systems", json!({"near_system": "Star 1", "limit": 100})),
		(
			"systems",
			json!({"center": [0, 0, 0], "radius_ly": 1500, "limit": 3, "filter": {"min_population": 21}}),
		),
		(
			"stations",
			json!({"center": [0, 0, 0], "radius_ly": 1500, "limit": 22}),
		),
	] {
		let mut query = query;
		query["radius_ly"] = json!(1500);
		let plain = format!("{API}/{kind}");
		let long = fixture.router(Duration::from_secs(6));
		let whole = json_body(call(&long, &plain, &query).await).await;
		assert_eq!(whole["search_complete"], true, "{whole}");
		// Only who asks for it reads about it, and only if there is more to find.
		let asked = format!("{plain}?resumable=true");
		assert_eq!(json_body(call(&long, &asked, &query).await).await, whole);
		let partial = json_body(call(&router, &plain, &query).await).await;
		assert_eq!(partial["search_complete"], false, "{partial}");
		assert_eq!(partial.get("continuation"), None);

		let mut answer = fixture.stopped(kind, &query).await;
		let mut stops = 1;
		while answer["search_complete"] == false {
			let continuation = &answer["continuation"];
			let token = &continuation["token"];
			assert_eq!(continuation["requests_left"], MOST_STEPS - stops);
			assert!(continuation["expires_in_seconds"].as_u64().unwrap() <= LIFETIME.as_secs());
			// The second half has all the time that it needs.
			let router = if stops < 3 { &router } else { &long };
			let (status, next) = go_on(router, &path, token).await;
			assert_eq!(status, StatusCode::OK, "{next}");
			assert!(
				next["searched_radius_ly"].as_f64() >= answer["searched_radius_ly"].as_f64(),
				"coverage never shrinks"
			);
			let (status, _) = go_on(router, &path, token).await;
			assert_eq!(status, StatusCode::GONE, "a token works once");
			stops += 1;
			if next["continuation"] == json!({"unavailable": "no_progress"}) {
				// The computer was too busy for one shell. Begin again.
				answer = fixture.stopped(kind, &query).await;
				stops = 1;
			} else {
				answer = next;
			}
		}
		assert_eq!(answer.get("continuation"), None);
		assert_eq!(found(answer), whole);
	}
	assert!(fixture.galaxy.continuations.lock().len() <= MOST_PER_CALLER);
	fixture.pool.close().await;
	drop(fixture.temp);
	server.stop().await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_search_does_not_go_on_with_other_data() -> anyhow::Result<()> {
	let mut server = IsolatedPostgres::start().await?;
	let fixture = Fixture::new(&server).await?;
	let path = format!("{API}/{CONTINUE}");
	let long = fixture.router(Duration::from_secs(6));
	let query = json!({"center": [0, 0, 0], "radius_ly": 1500, "limit": 100});
	let mut owner = fixture.database.connect().await?;

	// Between two requests.
	let answer = fixture.stopped("systems", &query).await;
	let token = &answer["continuation"]["token"];
	sqlx::raw_sql("DELETE FROM galaxy.station WHERE id = 124")
		.execute(&mut owner)
		.await?;
	let (status, refused) = go_on(&long, &path, token).await;
	assert_eq!(status, StatusCode::CONFLICT);
	assert_eq!(refused, json!({"error": "search_continuation_stale"}));
	assert_eq!(go_on(&long, &path, token).await.0, StatusCode::GONE);

	// While a request runs, also if it would finish the search.
	let answer = fixture.stopped("systems", &query).await;
	let token = &answer["continuation"]["token"];
	let mut held = sqlx::Connection::begin(&mut owner).await?;
	sqlx::raw_sql("LOCK TABLE galaxy.system IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *held)
		.await?;
	let change = async {
		waiting(&fixture.database).await?;
		// Clicks on the same button do not search twice.
		let (status, refused) = go_on(&long, &path, token).await;
		assert_eq!(status, StatusCode::CONFLICT);
		assert_eq!(refused, json!({"error": "search_continuation_running"}));
		sqlx::raw_sql("UPDATE galaxy.system SET population = 1000 WHERE address = 1")
			.execute(&mut *held)
			.await?;
		held.commit().await?;
		anyhow::Ok(())
	};
	let ((status, refused), changed) = tokio::join!(go_on(&long, &path, token), change);
	changed?;
	assert_eq!(status, StatusCode::CONFLICT);
	assert_eq!(refused, json!({"error": "search_continuation_stale"}));

	// A client that goes away can send the same token again.
	let answer = fixture.stopped("systems", &query).await;
	let token = &answer["continuation"]["token"];
	{
		let mut given_up = Box::pin(go_on(&long, &path, token));
		assert!(futures_util::poll!(&mut given_up).is_pending());
		let (_, refused) = go_on(&long, &path, token).await;
		assert_eq!(refused, json!({"error": "search_continuation_running"}));
	}
	let (status, mut answer) = go_on(&long, &path, token).await;
	assert_eq!(status, StatusCode::OK, "{answer}");
	// A busy computer may need more than one request for the rest.
	while answer["search_complete"] == false {
		let token = &answer["continuation"]["token"];
		let (status, next) = go_on(&long, &path, token).await;
		assert_eq!(status, StatusCode::OK, "{next}");
		answer = next;
	}
	assert_eq!(answer["rows"].as_array().unwrap().len(), 24);
	fixture.pool.close().await;
	server.stop().await
}

/// Until a search waits for a table.
async fn waiting(database: &IsolatedDatabase) -> anyhow::Result<()> {
	let mut db = database.connect().await?;
	while !sqlx::query_scalar::<_, bool>(
		"SELECT EXISTS (SELECT FROM pg_stat_activity WHERE usename = $1 AND \
		wait_event_type = 'Lock')",
	)
	.bind(LOGIN)
	.fetch_one(&mut db)
	.await?
	{
		tokio::time::sleep(Duration::from_millis(5)).await;
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn some_searches_can_only_start_over() -> anyhow::Result<()> {
	let mut server = IsolatedPostgres::start().await?;
	let fixture = Fixture::new(&server).await?;
	let router = fixture.router(SHORT);
	for (kind, filter, reason) in [
		(
			"systems",
			json!({"max_age_hours": 900_000}),
			"relative_time",
		),
		("bodies", json!({"no_footfall": true}), "relative_time"),
		(
			"hotspots",
			json!({"mineral": "platinum"}),
			"unsupported_search",
		),
	] {
		let path = format!("{API}/{kind}?resumable=true");
		let query = json!({"center": [0, 0, 0], "radius_ly": 1500, "limit": 50, "filter": filter});
		let answer = json_body(call(&router, &path, &query).await).await;
		assert_eq!(
			answer["continuation"],
			json!({"unavailable": reason}),
			"{answer}"
		);
	}
	// The time is up before the first shell.
	let query = json!({"center": [0, 0, 0], "radius_ly": 1500});
	let path = format!("{API}/systems?resumable=true");
	let answer = json_body(call(&fixture.router(Duration::ZERO), &path, &query).await).await;
	assert_eq!(
		answer["continuation"],
		json!({"unavailable": "no_progress"})
	);
	assert!(fixture.galaxy.continuations.lock().is_empty());

	// Each request that goes on is one more search of the same kind and shape.
	let count = async || {
		let app = query_test_app(&Temp::new());
		let measured = measured_routes(&app, None, fixture.galaxy.metrics.clone());
		let report = Request::get("/v1/dashboard/galaxy/search-requests")
			.header(header::AUTHORIZATION, format!("Bearer {READER}"))
			.body(Body::empty())
			.unwrap();
		let report = json_body(measured.oneshot(report).await.unwrap()).await;
		report["foreground"]["totals"]["requests"].as_u64().unwrap()
	};
	let query = json!({"center": [0, 0, 0], "radius_ly": 1500, "limit": 100});
	let answer = fixture.stopped("systems", &query).await;
	let before = count().await;
	let path = format!("{API}/{CONTINUE}");
	go_on(&router, &path, &json!("0".repeat(64))).await;
	assert_eq!(count().await, before);
	let (status, _) = go_on(&router, &path, &answer["continuation"]["token"]).await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(count().await, before + 1);
	fixture.pool.close().await;
	server.stop().await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn every_kind_that_can_go_on_uses_its_checkpoint() -> anyhow::Result<()> {
	let mut server = IsolatedPostgres::start().await?;
	let fixture = Fixture::new(&server).await?;
	let mut owner = fixture.database.connect().await?;
	sqlx::raw_sql(
		"INSERT INTO galaxy.carrier_material
			(station_id, observed_at, is_sale, materials, prices, quantities)
		SELECT s.id, now(), true, ARRAY[m.id], ARRAY[100], ARRAY[5]
		FROM galaxy.station AS s, galaxy.onfoot_material AS m WHERE m.symbol = 'aerogel'",
	)
	.execute(&mut owner)
	.await?;
	let app = query_test_app(&Temp::new());
	let reader = GalaxyReader::from(fixture.pool.clone());
	let mut db = reader.connect().await?.expect("the typed tables");
	let time = Duration::from_secs(6);
	// Four systems are between the checkpoint and the end of the radius.
	let area = Near::new([0.0; 3], 260.0, 5)?;
	let body = |filter: &Value| {
		json!({"center": [0, 0, 0], "radius_ly": 260, "limit": 5, "filter": filter}).to_string()
	};
	let carriers = json!({"material": "aerogel"});
	for kind in SearchKind::ALL
		.into_iter()
		.filter(|kind| kind.is_resumable())
	{
		let filter = match kind {
			SearchKind::Markets => json!({"rare": true}),
			SearchKind::CarrierMaterials => carriers.clone(),
			_ => json!({}),
		};
		let body = body(&filter);
		let from = Checkpoint::new(area, 240.0, Vec::new());
		let (answer, _) = part(&mut db, Ok(&app), kind, body.as_bytes(), Some(from), time).await;
		let answer = answer.unwrap_or_else(|error| panic!("{kind}: {error:?}"));
		let rows = answer["rows"].as_array().unwrap();
		for row in rows {
			let distance = row["distance_ly"].as_f64().unwrap();
			assert!(
				distance > 240.0,
				"{kind} read a finished shell again: {row}"
			);
		}
		if matches!(
			kind,
			SearchKind::Systems | SearchKind::Stations | SearchKind::CarrierMaterials
		) {
			assert_eq!(rows.len(), 4, "{kind}");
		}
		// It does not begin again with the checkpoint of another search.
		let from = Checkpoint::new(area.with_limit(6)?, 240.0, Vec::new());
		let (answer, left) = part(&mut db, Ok(&app), kind, body.as_bytes(), Some(from), time).await;
		assert!(answer.is_err(), "{kind} began again");
		assert_eq!(left, None, "{kind}");
	}

	// The same with a token. The rows found before stay.
	let body = body(&carriers);
	let kind = SearchKind::CarrierMaterials;
	let from = Checkpoint::new(area, 240.0, Vec::new());
	let (answer, _) = part(&mut db, Ok(&app), kind, body.as_bytes(), Some(from), time).await;
	let mut first = answer.unwrap()["rows"][0].clone();
	first["name"] = json!("found before");
	let mut kept = search(caller(&format!("Bearer {READER}")));
	kept.commander = Some(commander("synthetic"));
	kept.kind = kind;
	kept.body = body.into();
	let found = Ranked {
		rank: 0.0,
		distance_ly: 1.0,
		row: first.clone(),
	};
	kept.checkpoint = Checkpoint::new(area, 240.0, vec![found]);
	kept.version = data_version(&mut db).await?;
	drop(db);
	let token = json!(fixture.galaxy.continuations.save(kept, 1).unwrap());
	let path = format!("{API}/{CONTINUE}");
	let router = fixture.router(time);
	let (status, answer) = go_on(&router, &path, &token).await;
	assert_eq!(status, StatusCode::OK, "{answer}");
	assert_eq!(answer["search_complete"], true, "{answer}");
	assert_eq!(answer.get("continuation"), None);
	let rows = answer["rows"].as_array().unwrap();
	assert_eq!(rows.len(), 5, "{answer}");
	assert_eq!(rows[0], first);
	for row in &rows[1..] {
		assert_eq!(row["distance_ly"], 250.0);
	}
	assert_eq!(go_on(&router, &path, &token).await.0, StatusCode::GONE);
	fixture.pool.close().await;
	server.stop().await
}
