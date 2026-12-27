//! What callers together may cost, asked through the routes. The clock stands still
//! until a test moves it, or everything waits for a database that never answers.
use super::*;
use tokio::time::advance;

const SOL: [i32; 3] = [0, 0, 0];

/// The approved question about systems.
fn systems() -> Value {
	json!({"center": SOL})
}

fn stations() -> Value {
	json!({"center": SOL, "limit": 5, "filter": {"services": ["technology_broker"]}})
}

struct Answer {
	status: u16,
	retry: Option<u64>,
	body: Value,
}

impl Answer {
	async fn new(response: Response) -> Self {
		let retry = response.headers().get(RETRY_AFTER);
		let retry = retry.map(|value| value.to_str().unwrap().parse().unwrap());
		let (status, body) = read_json(response).await;
		if retry.is_some() {
			assert_eq!(body["retry_after_seconds"], json!(retry), "{body}");
		}
		Self {
			status: status.as_u16(),
			retry,
			body,
		}
	}

	async fn new_from(router: Router, request: Request<Body>) -> Self {
		Self::new(send(&router, request).await).await
	}

	fn is_limited(&self, limit: &str) -> bool {
		(self.status, &self.body["error"], &self.body["limit"])
			== (429, &json!("public_search_limited"), &json!(limit))
	}
}

impl Fixture {
	/// Everything that a caller at this address can send, claims included.
	async fn send_from(&self, address: &str, request: Request<Body>) -> Answer {
		Answer::new(send(&self.router, from(address, request)).await).await
	}

	async fn ask_from(&self, address: &str, kind: &str, query: &Value) -> Answer {
		let request = Request::post(format!("{PUBLIC}/{kind}"));
		let request = request.body(query.to_string().into()).unwrap();
		self.send_from(address, request).await
	}

	async fn load(&self) -> Value {
		get_json(&self.router, REPORT, Some(READER)).await.1["load"].clone()
	}

	/// Other measurements: how long each approval took, in their order.
	fn measured(&self, times: [f64; 2]) {
		let mut book = evidence(&environment());
		for (record, time) in book.runs[0].records.iter_mut().zip(times) {
			for sample in &mut record.samples {
				// Beside others it takes longer, which is not its own work.
				sample.latency_ms = if sample.phase == Phase::Concurrent {
					240.0
				} else {
					time
				};
			}
		}
		self.files.write("evidence.json", &json!(book));
		self.reread(Some(environment()));
	}
}

fn limits(caller_requests: u32, caller_ms: u32, all_ms: u32) -> Value {
	json!({"caller_requests_per_minute": caller_requests, "all_requests_per_minute": 1000,
		"caller_search_ms_per_minute": caller_ms, "all_search_ms_per_minute": all_ms})
}

#[tokio::test(start_paused = true)]
async fn every_request_counts_on_every_route_and_claims_change_nothing() {
	let fixture = Fixture::with_limits(true, &limits(12, 60_000, 60_000)).await;
	let one = "192.0.2.1";
	let get = |method: &str, path: &str| {
		let request = Request::builder().method(method).uri(path);
		request.body(Body::empty()).unwrap()
	};
	for _ in 0..2 {
		// Lists, refusals of every kind, and a body that is too large.
		assert_eq!(fixture.send_from(one, get("GET", PUBLIC)).await.status, 200);
		assert_eq!(
			fixture.send_from(one, get("HEAD", PUBLIC)).await.status,
			200
		);
		for (kind, query, status) in [
			("names", systems(), 404),
			("systems", json!({}), 400),
			("systems", json!({"center": SOL, "limit": 1}), 403),
			("bodies", json!(" ".repeat(MOST_BYTES)), 413),
		] {
			let answer = fixture.ask_from(one, kind, &query).await;
			assert_eq!((answer.status, answer.retry), (status, None), "{kind}");
		}
	}
	// Twelve were one minute's worth, on whichever route the next one comes.
	for route in ["systems", "stations", "names"] {
		let answer = fixture.ask_from(one, route, &systems()).await;
		assert!(answer.is_limited("caller"), "{}", answer.body);
		assert_eq!(answer.retry, Some(5));
		assert!(answer.body.get("alternatives").is_none());
	}
	assert!(
		fixture
			.send_from(one, get("GET", PUBLIC))
			.await
			.is_limited("caller")
	);

	// Nothing that a caller says makes them somebody else.
	for (name, value) in [
		("x-forwarded-for", "203.0.113.9"),
		("x-forwarded-for", "127.0.0.1"),
		("forwarded", "for=203.0.113.9"),
		("x-real-ip", "203.0.113.9"),
		("cookie", "__Host-eddington_session=owner"),
		("authorization", &format!("Bearer {READER}")),
		("x-cost", "0"),
	] {
		let mut request = get("GET", PUBLIC);
		request.headers_mut().insert(name, value.parse().unwrap());
		let answer = fixture.send_from(one, request).await;
		assert!(answer.is_limited("caller"), "{name}: {value}");
	}
	// Someone else is.
	let other = fixture.send_from("192.0.2.2", get("GET", PUBLIC)).await;
	assert_eq!(other.status, 200);
	assert_eq!(fixture.galaxy.connections(), 0);

	advance(Duration::from_secs(5)).await;
	assert_eq!(fixture.send_from(one, get("GET", PUBLIC)).await.status, 200);
	assert_eq!(fixture.send_from(one, get("GET", PUBLIC)).await.status, 429);

	let load = fixture.load().await;
	let counts = &load["since_start"];
	assert_eq!(counts["lists"], 4 + 1 + 1);
	assert_eq!(counts["refused"], 6);
	assert_eq!(counts["limited"]["caller_requests"], 3 + 1 + 7 + 1);
	assert_eq!(counts["requests"], 12 + 3 + 1 + 7 + 1 + 2);
	assert_eq!(
		load["now"]["callers"], 1,
		"the other has used nothing lately"
	);
	assert_eq!(load["now"]["open_requests"], 0);
	// Numbers only: nobody can read from it who asked, or for what.
	let text = load.to_string();
	assert!(!text.contains("192.0") && !text.contains("203.0"), "{text}");
}

#[tokio::test(start_paused = true)]
async fn someone_who_does_not_come_through_the_proxy_is_not_believed() {
	let fixture = Fixture::with_limits(true, &limits(3, 60_000, 60_000)).await;
	let ask = |forwarded: u8| {
		let mut request = Request::get(PUBLIC).body(Body::empty()).unwrap();
		let peer = SocketAddr::from(([198, 51, 100, 7], 4711));
		request.extensions_mut().insert(ConnectInfo(peer));
		let made_up = format!("192.0.2.{forwarded}").parse().unwrap();
		request.headers_mut().insert("x-forwarded-for", made_up);
		send(&fixture.router, request)
	};
	let mut statuses = Vec::new();
	for address in 0..5 {
		statuses.push(ask(address).await.status().as_u16());
	}
	assert_eq!(statuses, [200, 200, 200, 429, 429]);
	assert_eq!(fixture.load().await["since_start"]["untrusted_forwards"], 5);
}

#[tokio::test(start_paused = true)]
async fn a_search_costs_what_was_measured_and_cheaper_ones_are_offered() {
	let fixture = Fixture::with_limits(true, &limits(1000, 500, 600)).await;
	fixture.measured([200.0, 90.0]);
	let one = "192.0.2.1";
	for _ in 0..2 {
		// The database never answers. That doesn't make the search free.
		assert_eq!(
			fixture.ask_from(one, "systems", &systems()).await.status,
			503
		);
	}
	let answer = fixture.ask_from(one, "systems", &systems()).await;
	assert!(answer.is_limited("caller"), "{}", answer.body);
	// 100 of 500 ms are left, and a little more for the time that has passed.
	assert!(
		(10..=12).contains(&answer.retry.unwrap()),
		"{:?}",
		answer.retry
	);
	// This one would run right now, so the question can be changed instead.
	let alternatives = answer.body["alternatives"].as_array().unwrap();
	assert_eq!(alternatives.len(), 1);
	assert_eq!(alternatives[0]["kind"], "stations");
	assert_eq!(alternatives[0]["differs"], json!(["kind"]));
	assert!(!answer.body.to_string().contains("cost"));
	let answer = fixture.ask_from(one, "stations", &stations()).await;
	assert_eq!(answer.status, 503, "it ran");
	let answer = fixture.ask_from(one, "stations", &stations()).await;
	assert!(answer.is_limited("caller"));
	assert_eq!(answer.body["alternatives"], json!([]));

	// Others together have 110 ms left, whoever they are.
	let answer = fixture.ask_from("192.0.2.2", "systems", &systems()).await;
	assert!(answer.is_limited("everyone"), "{}", answer.body);
	let answer = fixture.ask_from("192.0.2.3", "stations", &stations()).await;
	assert_eq!(answer.status, 503);
	let answer = fixture.ask_from("192.0.2.4", "stations", &stations()).await;
	assert!(answer.is_limited("everyone"));

	advance(Duration::from_secs(answer.retry.unwrap())).await;
	let answer = fixture.ask_from("192.0.2.4", "stations", &stations()).await;
	assert_eq!(answer.status, 503, "waiting as long as told is enough");
	let counts = &fixture.load().await["since_start"];
	assert_eq!(counts["searches"], 5);
	assert_eq!(counts["measured_ms"], 2 * 200 + 3 * 90);
	assert_eq!(counts["limited"]["caller_search_ms"], 2);
	assert_eq!(counts["limited"]["all_search_ms"], 2);
}

#[tokio::test(start_paused = true)]
async fn a_search_beyond_the_limits_is_refused_for_good() {
	let fixture = Fixture::with_limits(true, &limits(1000, 100, 600)).await;
	fixture.measured([200.0, 90.0]);
	let answer = fixture.ask_from("192.0.2.1", "systems", &systems()).await;
	assert_eq!((answer.status, answer.retry), (403, None));
	assert_eq!(answer.body["reason"], "exceeds_limits");
	assert_eq!(answer.body["alternatives"][0]["kind"], "stations");
	let (_, list) = get_json(&fixture.router, PUBLIC, None).await;
	assert_eq!(list["searches"].as_array().unwrap().len(), 1);
	// The operator sees why, and what to change.
	let (_, report) = get_json(&fixture.router, REPORT, Some(READER)).await;
	let approved = |index: usize| {
		let one = &report["approved"][index];
		(one["cost_ms"].clone(), one["within_limits"].clone())
	};
	assert_eq!(approved(0), (json!(200), json!(false)));
	assert_eq!(approved(1), (json!(90), json!(true)));
	assert_eq!(approved(2), (Value::Null, Value::Null), "not measured");
}

#[tokio::test(start_paused = true)]
async fn leaving_frees_nothing_before_the_search_has_ended() {
	let fixture = Fixture::with_limits(true, &limits(1000, 60_000, 60_000)).await;
	let one = "192.0.2.1";
	let start = |address: &str| {
		let request = Request::post(format!("{PUBLIC}/systems"));
		let request = request.body(systems().to_string().into()).unwrap();
		let request = from(address, request);
		Box::pin(fixture.router.clone().oneshot(request))
	};
	let mut search = start(one);
	assert!(futures_util::poll!(&mut search).is_pending());
	drop(search);
	// The same caller retries at once, and someone else comes.
	for address in [one, "192.0.2.2"] {
		let answer = fixture.ask_from(address, "systems", &systems()).await;
		assert_eq!(answer.status, 429);
		assert_eq!(answer.body["error"], "public_search_busy");
		assert_eq!(answer.body["limit"], "everyone");
		assert_eq!(answer.retry, Some(2));
	}
	let load = fixture.load().await;
	assert_eq!(load["now"]["open_requests"], 1);
	assert_eq!(
		load["since_start"]["searches"], 1,
		"a busy one isn't charged"
	);
	// It ends when the database gives up.
	tokio::time::sleep(Duration::from_secs(1)).await;
	let load = fixture.load().await;
	assert_eq!(load["now"]["open_requests"], 0);
	assert_eq!(load["since_start"]["abandoned"], 1);
	assert_eq!(load["since_start"]["limited"]["all_busy"], 2);
	assert_eq!(
		fixture.ask_from(one, "systems", &systems()).await.status,
		503
	);

	// Bodies that never end hold two places of their caller, not those of others.
	let stuck = || {
		let never = futures_util::stream::pending::<std::io::Result<Bytes>>();
		let request = Request::post(format!("{PUBLIC}/systems"));
		let request = request.body(Body::from_stream(never)).unwrap();
		Box::pin(fixture.router.clone().oneshot(from(one, request)))
	};
	let mut held = [stuck(), stuck()];
	for request in &mut held {
		assert!(futures_util::poll!(request).is_pending());
	}
	let answer = fixture.ask_from(one, "systems", &json!({})).await;
	assert_eq!(
		(answer.status, &answer.body["limit"]),
		(429, &json!("caller"))
	);
	assert_eq!(
		fixture
			.ask_from("192.0.2.2", "systems", &json!({}))
			.await
			.status,
		400
	);
	drop(held);
	assert_eq!(
		fixture.ask_from(one, "systems", &json!({})).await.status,
		400
	);
}

#[tokio::test]
async fn alternatives_say_how_they_differ_from_the_question() {
	let fixture = Fixture::new(true).await;
	let near = |query: Value| {
		let fixture = &fixture;
		async move {
			let answer = fixture.ask_from("192.0.2.1", "stations", &query).await;
			assert_eq!(answer.body["alternatives"][1]["differs"], json!(["kind"]));
			answer.body["alternatives"][0].clone()
		}
	};
	let filter = json!({"services": ["technology_broker"], "include_carriers": true,
		"name": "a private thought"});
	let query = json!({"center": [3, 0, 0], "radius_ly": 500, "limit": 50, "filter": filter});
	let alternative = near(query).await;
	assert_eq!(
		alternative["differs"],
		json!([
			"radius_ly",
			"limit",
			"filter.include_carriers",
			"filter.name"
		])
	);
	assert!(!alternative.to_string().contains("private thought"));
	// The place counts only if it is outside of the region.
	let mut elsewhere = stations();
	elsewhere["center"] = json!([6, 0, 0]);
	assert_eq!(near(elsewhere).await["differs"], json!(["center"]));
	// Nothing is compared with a question that can't be read.
	let answer = fixture.ask_from("192.0.2.1", "stations", &json!(1)).await;
	assert!(answer.body["alternatives"][0].get("differs").is_none());

	fixture.files.write("evidence.json", &json!(1));
	fixture.reread(Some(environment()));
	let answer = fixture.ask_from("192.0.2.1", "stations", &stations()).await;
	assert_eq!((answer.status, answer.retry), (503, Some(60)));
}

/// Searches of visitors that hang, because somebody locked what they read.
#[tokio::test]
#[ignore = "disposable PostgreSQL databases"]
async fn the_owner_searches_while_visitors_use_all_that_they_may() -> Result<()> {
	let mut database = TestDatabase::create().await?;
	let login = format!("{}_reader", database.name());
	database.register_role_cleanup(vec![login.clone()])?;
	let mut db = database.connect().await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {login} LOGIN")))
		.execute(&mut db)
		.await?;
	typed_galaxy(&mut db, database.connect().await?, &login, &[system()]).await?;
	let pool = PgPoolOptions::new()
		.max_connections(2)
		.connect_lazy_with(database.options().username(&login));
	let galaxy = GalaxyReader::from(pool.clone());
	let files = Files::new(&galaxy.environment(DEPLOYMENT).await?);
	let config = files.config(true, &limits(100, 60_000, 60_000));
	let public = PublicSearch::new(config, Some(galaxy.clone()), SearchMetrics::new());
	public.refresh().await;
	let temp = Temp::new();
	let options = dashboard::Options {
		public_search: Some(public.clone()),
		..Default::default()
	};
	let router = all_routes(
		&commander(&temp),
		None,
		Some(galaxy.clone()),
		None,
		&options,
	)?;
	let visit = |address: String| {
		let request = Request::post(format!("{PUBLIC}/stations"));
		let request = request.body(stations().to_string().into()).unwrap();
		Answer::new_from(router.clone(), from(&address, request))
	};
	assert_eq!(visit("192.0.2.1".into()).await.status, 200);

	let mut locking = database.connect().await?;
	sqlx::raw_sql("BEGIN; LOCK TABLE galaxy.station IN ACCESS EXCLUSIVE MODE")
		.execute(&mut locking)
		.await?;
	let stuck = tokio::spawn(visit("192.0.2.1".into()));
	tokio::time::timeout(Duration::from_secs(5), async {
		while galaxy.in_use() == 0 {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
	})
	.await
	.expect("visitor did not acquire a galaxy connection");
	let bearer = format!("Bearer {READER}");
	let owner = [("authorization", bearer.as_str())];
	let (path, query) = (format!("{OWNER}/systems"), systems());
	for caller in 2..30 {
		let (visitor, (status, own)) = tokio::join!(
			visit(format!("192.0.2.{caller}")),
			post_json(&router, &path, &owner, &query),
		);
		assert_eq!(visitor.status, 429);
		assert_eq!(status, StatusCode::OK, "{own}");
		assert_eq!(own["rows"][0]["name"], "Sol");
	}
	assert!(!stuck.is_finished(), "a visitor was searching all the time");

	// If the owner needs every connection, a visitor doesn't line up for one.
	sqlx::raw_sql("ROLLBACK").execute(&mut locking).await?;
	stuck.await?;
	let held = [galaxy.acquire().await?, galaxy.acquire().await?];
	let answer = visit("192.0.2.1".into()).await;
	assert_eq!((answer.status, answer.retry), (429, Some(2)));
	drop(held);
	pool.close().await;
	Ok(())
}
