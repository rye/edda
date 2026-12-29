//! The policy without a database, and everyone's rights with one.
use super::*;
use crate::{
	App,
	accounts_tests::{ORIGIN, accounts, signed_in},
	commanders::{Commanders, Entry},
	dashboard,
	galaxy::test_routes::READER,
	startup::all_routes,
	tests::{Temp, query_test_app, record_journal, typed_galaxy},
};
use axum::{
	body::Bytes,
	extract::ConnectInfo,
	http::{Request, header},
};
use chrono::{TimeDelta, Utc};
use edd_galaxy_search::qualify::{
	Book, Data, End, Nearby, Phase, Record, Region, Run, Sample, strategy_revision,
};
use edd_test_support::TestDatabase;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::{
	collections::BTreeSet,
	fs,
	net::SocketAddr,
	sync::atomic::{AtomicUsize, Ordering},
};
use tower::ServiceExt;

mod load_tests;

const PUBLIC: &str = "/v1/public/search";
const OWNER: &str = "/v1/galaxy/search";
const DASHBOARD: &str = "/v1/dashboard/search/galaxy";
const DEPLOYMENT: &str = "fixture";

/// The proxy that these tests ask through, unless a test names another peer.
const PROXY: &str = "127.0.0.1";

fn criteria() -> Value {
	json!({
		"max_latency_ms": 250.0, "max_statements": 10, "max_blocks": 1000,
		"min_share_within": 0.7, "confidence": 0.95, "min_samples": 10, "min_clients": 4,
		"max_evidence_age_hours": 48, "max_environment_age_minutes": 30, "max_size_change": 1.2,
	})
}

fn environment() -> Environment {
	serde_json::from_value(json!({
		"read_at": Utc::now(), "deployment": DEPLOYMENT, "postgres": 180_000, "migrations": [70],
		"indexes": [], "settings": {}, "table_bytes": {},
	}))
	.unwrap()
}

/// The approvals of these tests. All start near Sol.
fn approvals() -> Value {
	json!([
		{"kind": "systems", "within_ly": 5, "request": {"center": [0, 0, 0]}},
		{"kind": "stations", "within_ly": 5,
			"request": {"center": [0, 0, 0], "limit": 5, "filter": {"services": ["technology_broker"]}}},
		{"kind": "bodies", "within_ly": 5, "request": {"center": [0, 0, 0], "limit": 3}},
	])
}

/// Made-up measurements that prove every approval but the one of bodies, as if they
/// came from a copy of the galaxy.
fn evidence(environment: &Environment) -> Book {
	let samples = Phase::ALL.into_iter().flat_map(|phase| {
		(0..10).map(move |_| Sample {
			phase,
			end: End::Complete,
			latency_ms: 20.0,
			statements: 3,
			shells: 1,
			searches: 1,
			rows: 5,
			blocks: Some(100),
		})
	});
	let samples: Vec<_> = samples.collect();
	let approvals = approvals();
	let records = approvals.as_array().unwrap()[..2].iter().map(|approval| {
		let kind = approval["kind"].as_str().unwrap();
		let request = approval["request"].to_string();
		Record {
			question: Candidate::read(kind, request.as_bytes()).unwrap().question,
			region: Region {
				center: [0.0; 3],
				within_ly: 5.0,
			},
			strategy_revision: strategy_revision(kind).unwrap(),
			systems_nearby: Nearby { fewest: 1, most: 1 },
			strategies: BTreeSet::new(),
			stops: BTreeSet::new(),
			access: BTreeSet::new(),
			samples: samples.clone(),
		}
	});
	Book {
		runs: vec![Run {
			measured_at: Utc::now() - TimeDelta::hours(1),
			data: Data::GalaxyCopy,
			environment: environment.clone(),
			search_time_ms: 4000,
			clients: 8,
			connections: 2,
			records: records.collect(),
		}],
		..Book::default()
	}
}

/// A galaxy at an address that only counts who connects.
struct Unused {
	reader: GalaxyReader,
	connected: Arc<AtomicUsize>,
}

impl Unused {
	async fn new() -> Self {
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
		let port = listener.local_addr().unwrap().port();
		let connected = Arc::new(AtomicUsize::new(0));
		let counted = Arc::clone(&connected);
		tokio::spawn(async move {
			while listener.accept().await.is_ok() {
				counted.fetch_add(1, Ordering::SeqCst);
			}
		});
		let options = PgConnectOptions::new()
			.host("127.0.0.1")
			.port(port)
			.username("nobody");
		let pool = PgPoolOptions::new()
			.acquire_timeout(Duration::from_millis(500))
			.connect_lazy_with(options);
		Self {
			reader: pool.into(),
			connected,
		}
	}

	fn connections(&self) -> usize {
		self.connected.load(Ordering::SeqCst)
	}
}

/// The operator's files.
struct Files(tempfile::TempDir);

impl Files {
	fn new(environment: &Environment) -> Self {
		let files = Self(tempfile::tempdir().unwrap());
		files.write("approvals.json", &approvals());
		files.write("criteria.json", &criteria());
		files.write("evidence.json", &json!(evidence(environment)));
		files
	}

	fn write(&self, name: &str, value: &Value) {
		fs::write(self.0.path().join(name), value.to_string()).unwrap();
	}

	fn config(&self, enabled: bool, limits: &Value) -> Config {
		let config: Config = serde_json::from_value(json!({
			"enabled": enabled, "deployment": DEPLOYMENT, "approvals": "approvals.json",
			"criteria": "criteria.json", "evidence": "evidence.json",
			"trusted_proxies": [PROXY], "limits": limits,
		}))
		.unwrap();
		config.rebased(self.0.path())
	}
}

fn routes(app: &App, galaxy: Option<GalaxyReader>, options: &dashboard::Options) -> Router {
	all_routes(&app.clone().into(), None, galaxy, None, options).unwrap()
}

/// A policy in force without a database.
struct Fixture {
	files: Files,
	galaxy: Unused,
	public: PublicSearch,
	router: Router,
	_temp: Temp,
}

/// Limits that only tests about limits reach.
fn roomy() -> Value {
	json!({"caller_requests_per_minute": 60_000, "all_requests_per_minute": 60_000,
		"caller_search_ms_per_minute": 60_000, "all_search_ms_per_minute": 60_000})
}

impl Fixture {
	async fn new(enabled: bool) -> Self {
		Self::with_limits(enabled, &roomy()).await
	}

	async fn with_limits(enabled: bool, limits: &Value) -> Self {
		let temp = Temp::new();
		let (files, galaxy) = (Files::new(&environment()), Unused::new().await);
		let reader = Some(galaxy.reader.clone());
		let metrics = SearchMetrics::new();
		let public = PublicSearch::new(
			files.config(enabled, limits),
			reader.clone(),
			metrics.clone(),
		);
		let options = dashboard::Options {
			search_metrics: metrics,
			public_search: Some(public.clone()),
			..Default::default()
		};
		let fixture = Self {
			router: routes(&query_test_app(&temp), reader, &options),
			files,
			galaxy,
			public,
			_temp: temp,
		};
		fixture.reread(Some(environment()));
		fixture
	}

	/// Reads the files again, for a database that looks like this.
	fn reread(&self, environment: Option<Environment>) {
		let config = &self.public.0.config;
		let policy = Policy::read(config);
		self.public
			.set(Current::new(policy, environment, config.limits));
	}

	async fn ask(&self, kind: &str, query: &Value) -> (StatusCode, Value) {
		post_json(&self.router, &format!("{PUBLIC}/{kind}"), &[], query).await
	}

	async fn reason(&self, kind: &str, query: &Value) -> (StatusCode, Value) {
		let (status, answer) = self.ask(kind, query).await;
		(status, answer["reason"].clone())
	}
}

/// A request that the proxy passes on for somebody at this address.
fn from(address: &str, mut request: Request<Body>) -> Request<Body> {
	let proxy = SocketAddr::new(PROXY.parse().unwrap(), 4711);
	request.extensions_mut().insert(ConnectInfo(proxy));
	let address = address.parse().unwrap();
	request.headers_mut().append("x-forwarded-for", address);
	request
}

async fn send(router: &Router, request: Request<Body>) -> Response {
	router.clone().oneshot(request).await.unwrap()
}

async fn post_json(
	router: &Router,
	path: &str,
	headers: &[(&str, &str)],
	query: &Value,
) -> (StatusCode, Value) {
	let mut request = Request::post(path).header(header::HOST, "api.internal.test");
	for (name, value) in headers {
		request = request.header(*name, *value);
	}
	let response = send(router, request.body(query.to_string().into()).unwrap()).await;
	if path.starts_with(PUBLIC) {
		assert!(!response.headers().contains_key("x-eddington-commander"));
	}
	read_json(response).await
}

async fn get_json(router: &Router, path: &str, token: Option<&str>) -> (StatusCode, Value) {
	let mut request = Request::get(path);
	if let Some(token) = token {
		request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
	}
	read_json(send(router, request.body(Body::empty()).unwrap()).await).await
}

async fn read_json(response: Response) -> (StatusCode, Value) {
	let status = response.status();
	let body = axum::body::to_bytes(response.into_body(), 1 << 20)
		.await
		.unwrap();
	(status, serde_json::from_slice(&body).unwrap_or_default())
}

#[tokio::test]
async fn public_search_is_off_until_it_is_enabled() {
	let query = json!({"center": [0, 0, 0]});
	let temp = Temp::new();
	let absent = routes(&query_test_app(&temp), None, &dashboard::Options::default());
	let prepared = Fixture::new(false).await;
	for router in [&absent, &prepared.router] {
		let (status, _) = post_json(router, &format!("{PUBLIC}/systems"), &[], &query).await;
		assert_eq!(status, StatusCode::NOT_FOUND);
		assert_eq!(get_json(router, PUBLIC, None).await.0, 404);
		assert_eq!(get_json(router, REPORT, None).await.0, 401);
	}
	let (_, report) = get_json(&absent, REPORT, Some(READER)).await;
	assert_eq!(report["status"], "not_configured");
	// The operator reviews the policy before anyone can use it.
	let (_, report) = get_json(&prepared.router, REPORT, Some(READER)).await;
	assert_eq!(report["enabled"], false);
	let decisions: Vec<_> = report["approved"]
		.as_array()
		.unwrap()
		.iter()
		.map(|one| (&one["decision"]["verdict"], &one["decision"]["reason"]))
		.collect();
	let proven = (&json!("proven_within_bounds"), &json!("measured"));
	assert_eq!(
		decisions,
		[
			proven,
			proven,
			(&json!("insufficient_evidence"), &json!("not_measured"))
		]
	);
	assert_eq!(report["approved"][0]["request"]["limit"], 20, "defaults");
}

#[tokio::test]
#[expect(
	clippy::too_many_lines,
	reason = "one table has every kind of refusal, and one fixture counts the connections"
)]
async fn unapproved_requests_are_refused_before_the_database_is_used() {
	let fixture = Fixture::new(true).await;
	let sol = [0, 0, 0];
	for (kind, query, status, reason) in [
		// Nothing falls back to a commander's position or journal.
		("systems", json!({}), 400, "needs_private_data"),
		(
			"bodies",
			json!({"center": sol, "limit": 3, "filter": {"hide_completed": true}}),
			400,
			"needs_private_data",
		),
		(
			"stations",
			json!({"center": sol, "filter": {"technology_broker_type": "guardian"}}),
			400,
			"needs_private_data",
		),
		(
			"markets",
			json!({"center": sol, "filter": {"commodity": "gold",
				"station": {"max_broker_evidence_age_hours": 5}}}),
			400,
			"needs_private_data",
		),
		// Looking up a name would already need the database.
		(
			"systems",
			json!({"near_system": "Sol"}),
			400,
			"place_not_resolved",
		),
		(
			"systems",
			json!({"center": sol, "near_system": "Sol"}),
			400,
			"invalid_request",
		),
		(
			"systems",
			json!({"center": sol, "commander": "local"}),
			400,
			"invalid_request",
		),
		(
			"stations",
			json!({"center": sol, "filter": {"broker_reports": {}}}),
			400,
			"invalid_request",
		),
		("systems", json!("Sol"), 400, "invalid_request"),
		// The public route cannot start or resume a private search.
		(
			"systems?resumable=true",
			json!({"center": sol}),
			400,
			"invalid_request",
		),
		(
			"systems",
			json!({"center": sol, "limit": 101}),
			400,
			"invalid_request",
		),
		// Near misses, cheaper looking ones too.
		(
			"systems",
			json!({"center": sol, "limit": 19}),
			403,
			"not_approved",
		),
		(
			"systems",
			json!({"center": sol, "radius_ly": 99}),
			403,
			"not_approved",
		),
		("systems", json!({"center": [0, 6, 0]}), 403, "not_approved"),
		(
			"systems",
			json!({"center": sol, "filter": {"name_prefix": "So"}}),
			403,
			"not_approved",
		),
		(
			"systems",
			json!({"center": sol, "filter": {"bodies": [{"like": {"landable": true}}]}}),
			403,
			"not_approved",
		),
		(
			"stations",
			json!({"center": sol, "limit": 5,
				"filter": {"services": ["technology_broker", "repair"]}}),
			403,
			"not_approved",
		),
		("changes", json!({"center": sol}), 403, "not_approved"),
		// Approved, but nobody measured it.
		(
			"bodies",
			json!({"center": sol, "limit": 3}),
			403,
			"not_proven",
		),
	] {
		let (found, answer) = fixture.ask(kind, &query).await;
		assert_eq!(
			(found.as_u16(), &answer["reason"]),
			(status, &json!(reason)),
			"{kind} {query}"
		);
		assert_eq!(answer["error"], "public_search_refused");
		assert_eq!(answer["all_alternatives"], PUBLIC);
		let alternatives = answer["alternatives"].as_array().unwrap();
		assert_eq!(alternatives.len(), 2, "only what would run");
		assert!(alternatives.iter().all(|one| one["kind"] != "bodies"));
		if kind == "stations" {
			assert_eq!(alternatives[0]["kind"], "stations", "its own kind first");
		}
	}
	assert_eq!(
		fixture
			.reason("continue", &json!({"token": "synthetic"}))
			.await,
		(StatusCode::NOT_FOUND, json!("unknown_search"))
	);
	for other in [
		"names",
		"terms",
		"boxel-gaps",
		"route",
		"grand-tour",
		"read-systems",
		"read-station",
		"history",
		"systems:batch",
		"deep-searches",
	] {
		let (status, reason) = fixture.reason(other, &json!({"center": sol})).await;
		assert_eq!(
			(status.as_u16(), reason),
			(404, json!("unknown_search")),
			"{other}"
		);
	}
	assert_eq!(fixture.galaxy.connections(), 0);
	let searches = "/v1/dashboard/galaxy/search-requests";
	let (_, counted) = get_json(&fixture.router, searches, Some(READER)).await;
	assert_eq!(counted["foreground"]["totals"]["requests"], 0);

	// An alternative is a whole request, and would be run. It is the first to connect.
	let (_, list) = get_json(&fixture.router, PUBLIC, None).await;
	assert_eq!(list["status"], "available");
	assert_eq!(list["searches"].as_array().unwrap().len(), 2);
	assert_eq!(fixture.galaxy.connections(), 0);
	let (status, _) = fixture
		.ask("systems", &list["searches"][0]["request"])
		.await;
	assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
	assert!(fixture.galaxy.connections() > 0);
}

#[tokio::test]
async fn no_caller_gets_more_by_claiming_to_be_somebody() {
	let fixture = Fixture::new(true).await;
	let bearer = format!("Bearer {READER}");
	for (name, value) in [
		("authorization", bearer.as_str()),
		("cookie", "__Host-eddington_session=owner"),
		("x-eddington-commander", "local"),
		("x-owner", "true"),
	] {
		for (query, reason) in [
			(json!({}), "needs_private_data"),
			(json!({"center": [0, 0, 0], "limit": 1}), "not_approved"),
		] {
			let path = format!("{PUBLIC}/systems");
			let (_, answer) = post_json(&fixture.router, &path, &[(name, value)], &query).await;
			assert_eq!(answer["reason"], reason, "{name}");
		}
		let hidden = json!({"center": [0,0,0], "limit": 3, "filter": {"hide_completed": true}});
		let (status, answer) = post_json(
			&fixture.router,
			&format!("{PUBLIC}/bodies"),
			&[(name, value)],
			&hidden,
		)
		.await;
		assert_eq!(status, StatusCode::BAD_REQUEST, "{name}");
		assert_eq!(answer["reason"], "needs_private_data", "{name}");
	}
	let query = json!({"center": [0, 0, 0]});
	for parameters in ["commander=local", "owner=1", ""] {
		let path = format!("{PUBLIC}/systems?{parameters}");
		let (status, answer) = post_json(&fixture.router, &path, &[], &query).await;
		assert_eq!(
			(status.as_u16(), &answer["reason"]),
			(400, &json!("invalid_request"))
		);
	}
	assert_eq!(fixture.galaxy.connections(), 0);
}

#[tokio::test]
async fn refusals_follow_the_evidence_and_the_approvals() {
	let fixture = Fixture::new(true).await;
	let query = json!({"center": [0, 0, 0]});
	let refused =
		|status: u16, reason: &str| (StatusCode::from_u16(status).unwrap(), json!(reason));
	let not_proven = refused(403, "not_proven");

	// The database is not as it was, was read too long ago, or not at all.
	let mut changed = environment();
	changed.postgres += 1;
	let mut old = environment();
	old.read_at -= TimeDelta::hours(1);
	for environment in [Some(changed), Some(old), None] {
		fixture.reread(environment);
		assert_eq!(fixture.reason("systems", &query).await, not_proven);
		let (_, list) = get_json(&fixture.router, PUBLIC, None).await;
		assert_eq!(list["searches"], json!([]), "nothing to offer");
	}

	let proven = evidence(&environment());
	let mut withdrawn = json!(proven);
	withdrawn["withdrawn"] = json!([{"at": Utc::now(), "scope": "everything", "why": "secret"}]);
	let mut synthetic = json!(proven);
	synthetic["runs"][0]["data"] = json!("synthetic");
	let mut slow = json!(proven);
	for sample in slow["runs"][0]["records"][0]["samples"]
		.as_array_mut()
		.unwrap()
	{
		sample["latency_ms"] = json!(900.0);
	}
	let mut format = json!(proven);
	format["format"] = json!(99);
	for book in [withdrawn, synthetic, slow, format] {
		fixture.files.write("evidence.json", &book);
		fixture.reread(Some(environment()));
		let (status, answer) = fixture.ask("systems", &query).await;
		assert_eq!((status, answer["reason"].clone()), not_proven);
		assert!(!answer.to_string().contains("secret"));
	}

	// What can't be read admits nobody.
	for (name, broken) in [
		("evidence.json", json!({"runs": "secret"})),
		("criteria.json", json!({"secret": 1})),
		(
			"approvals.json",
			json!([{"kind": "systems", "request": {}, "within_ly": -1}]),
		),
		(
			"approvals.json",
			json!([{"kind": "systems", "request": {}, "within_ly": 1, "x": 1}]),
		),
	] {
		let fixture = Fixture::new(true).await;
		fixture.files.write(name, &broken);
		fixture.reread(Some(environment()));
		let (status, answer) = fixture.ask("systems", &query).await;
		assert_eq!(
			(status, answer["reason"].clone()),
			refused(503, "unavailable")
		);
		assert!(!answer.to_string().contains("secret"));
		let (_, list) = get_json(&fixture.router, PUBLIC, None).await;
		assert_eq!(list, json!({"status": "unavailable", "searches": []}));
		let (_, report) = get_json(&fixture.router, REPORT, Some(READER)).await;
		assert_eq!(report["status"], "unusable");
		let problem = report["problem"].as_str().unwrap();
		assert!(
			problem.contains(name.strip_suffix(".json").unwrap()),
			"{problem}"
		);
	}

	// An approval that asks for private data is shown, and admits nothing.
	fixture.files.write("evidence.json", &json!(proven));
	let private = json!([{"kind": "systems", "request": {}, "within_ly": 5}]);
	fixture.files.write("approvals.json", &private);
	fixture.reread(Some(environment()));
	assert_eq!(
		fixture.reason("systems", &query).await,
		refused(403, "not_approved")
	);
	assert_eq!(
		fixture.reason("systems", &json!({})).await,
		refused(400, "needs_private_data")
	);
	let (_, report) = get_json(&fixture.router, REPORT, Some(READER)).await;
	assert_eq!(
		report["approved"][0]["decision"]["reason"],
		"needs_private_data"
	);

	// Nothing counts before the first look, or long after the last one.
	let config = &fixture.public.0.config;
	let mut last = Current::new(Policy::read(config), Some(environment()), config.limits);
	last.at -= STALE;
	fixture.public.set(last);
	assert_eq!(
		fixture.reason("systems", &query).await,
		refused(503, "unavailable")
	);
	assert_eq!(fixture.galaxy.connections(), 0);
}

#[tokio::test]
async fn slow_and_large_bodies_hold_up_only_the_public() {
	let fixture = Fixture::new(true).await;
	let path = format!("{PUBLIC}/systems");
	let post = |caller: usize, body: Body| {
		let request = Request::post(&path).body(body).unwrap();
		let request = from(&format!("192.0.2.{caller}"), request);
		Box::pin(fixture.router.clone().oneshot(request))
	};
	let large = post(1, vec![b' '; MOST_BYTES + 1].into()).await.unwrap();
	assert_eq!(large.status(), StatusCode::PAYLOAD_TOO_LARGE);
	assert_eq!(large.headers()[header::CACHE_CONTROL], "no-store");
	let mut held: Vec<_> = (0..READING)
		.map(|caller| {
			let never = futures_util::stream::pending::<std::io::Result<Bytes>>();
			post(caller, Body::from_stream(never))
		})
		.collect();
	for request in &mut held {
		assert!(futures_util::poll!(request).is_pending());
	}
	let query = json!({"center": [0, 0, 0]});
	let (status, answer) = fixture.ask("systems", &query).await;
	assert_eq!(
		(status.as_u16(), &answer["error"]),
		(429, &json!("public_search_busy"))
	);
	// The owner's searches have places of their own.
	let bearer = format!("Bearer {READER}");
	let owner = [("authorization", bearer.as_str())];
	let invalid = json!({"limit": "x"});
	let (status, _) = post_json(
		&fixture.router,
		&format!("{OWNER}/systems"),
		&owner,
		&invalid,
	)
	.await;
	assert_eq!(status, StatusCode::BAD_REQUEST);
	drop(held);

	// One search at a time, also when its caller has left.
	let mut first = post(1, query.to_string().into());
	assert!(futures_util::poll!(&mut first).is_pending());
	drop(first);
	let (status, _) = fixture.ask("systems", &query).await;
	assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
	tokio::time::timeout(Duration::from_secs(5), async {
		while fixture.public.0.searching.available_permits() == 0 {
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await
	.unwrap();
}

#[test]
fn enabling_needs_accounts_and_a_galaxy() {
	let config = |text: &str| toml_config(text).unwrap();
	let files = "approvals = 'a'\ncriteria = 'c'\nevidence = 'e'\n";
	let prepared = config(&format!("deployment = 'one'\n{files}"));
	assert!(!prepared.enabled, "off by default");
	let reader = crate::database::GalaxyConfig {
		database: Some("galaxy"),
		..Default::default()
	};
	prepared.validate(false, reader).unwrap();
	let enabled = config(&format!("enabled = true\ndeployment = 'one'\n{files}"));
	enabled.validate(true, reader).unwrap();
	enabled.validate(false, reader).unwrap_err();
	enabled
		.validate(true, crate::database::GalaxyConfig::default())
		.unwrap_err();
	let privileged = crate::database::GalaxyConfig {
		allow_privileged_login: true,
		..reader
	};
	prepared.validate(false, privileged).unwrap();
	enabled.validate(true, privileged).unwrap_err();
	let limited = |text: &str| {
		config(&format!(
			"deployment = 'one'\n{files}[edd-ingest-api.public_search.limits]\n{text}"
		))
	};
	limited("caller_requests_per_minute = 7")
		.validate(true, reader)
		.unwrap();
	limited("caller_requests_per_minute = 0")
		.validate(true, reader)
		.unwrap_err();
	config(&format!("deployment = ' '\n{files}"))
		.validate(true, reader)
		.unwrap_err();
	for incomplete in [
		files,
		"enabled = true",
		"deployment = 'one'\nenabeld = true",
		"deployment = 'one'\ntrusted_proxies = ['proxy.example.test']",
	] {
		assert!(toml_config(incomplete).is_err(), "{incomplete}");
	}
}

/// Reads the table as the API does.
fn toml_config(table: &str) -> Result<Config> {
	let directory = tempfile::tempdir()?;
	let path = directory.path().join("eddington.toml");
	fs::write(
		&path,
		format!(
			"[edd-ingest-api]\ndata_dir = 'data'\ntoken_file = 'c'\nreader_token_file = 'r'\n\
				collector_id = 'x'\n[edd-ingest-api.public_search]\n{table}\n"
		),
	)?;
	let arguments = ["edd-ingest-api".into(), "--config".into(), path.into()];
	let (_, services) = crate::config::parse_from(arguments)?;
	let config = services.public_search.expect("the table");
	assert_eq!(config.evidence, directory.path().join("e"));
	Ok(config)
}

/// Broker 4 is of a kind that only the commander's journal knows.
fn system() -> Value {
	json!({
		"id64": 10_477_373_803_u64, "name": "Sol", "date": "2026-01-02T00:00:00Z",
		"coords": {"x": 0, "y": 0, "z": 0}, "population": 5,
		"stations": [{"id": 4, "name": "Port", "type": "Coriolis Starport",
			"updateTime": "2026-01-02T00:00:00Z", "services": ["Technology Broker"]}],
	})
}

/// Include the companion routes as well as the journal position and broker unlock.
fn commander(temp: &Temp) -> Commanders {
	let app = query_test_app(temp);
	let unlock = json!({"timestamp": "2026-05-10T00:00:00Z", "event": "TechnologyBroker",
		"BrokerType": "guardian", "MarketID": 4, "Commodities": [], "Materials": [],
		"ItemsUnlocked": [{"Name": "Synthetic_Unlock"}]});
	let place = json!({"timestamp": "2026-05-10T00:01:00Z", "event": "Location",
		"StarSystem": "Hideout", "SystemAddress": 9, "StarPos": [30, 4, 0]});
	record_journal(&app, &[unlock, place]).unwrap();
	let reader = app.credentials.reader;
	let companion = crate::companion::routes(temp.0.join("companion"), &app, None).unwrap();
	let entry = Entry {
		companion: Some(companion),
		..app.into()
	};
	Commanders::new(reader, vec![entry])
}

/// The status of one request for everybody, by the headers that they send.
async fn statuses(
	router: &Router,
	path: &str,
	query: Option<&Value>,
	callers: &[Vec<(&str, &str)>],
) -> Vec<u16> {
	let mut statuses = Vec::new();
	for headers in callers {
		let mut request = match query {
			Some(_) => Request::post(path),
			None => Request::get(path),
		}
		.header(header::HOST, "api.internal.test");
		for (name, value) in headers {
			request = request.header(*name, *value);
		}
		let body = query.map_or_else(Body::empty, |query| query.to_string().into());
		let response = send(router, request.body(body).unwrap()).await;
		statuses.push(response.status().as_u16());
	}
	statuses
}

#[tokio::test]
#[ignore = "disposable PostgreSQL databases"]
#[expect(
	clippy::too_many_lines,
	reason = "every caller asks the same two servers, whose answers are compared"
)]
async fn everyone_keeps_their_rights_and_the_public_gets_only_its_searches() -> Result<()> {
	let (people, accounts) = accounts().await?;
	let user = signed_in(&people, "user@example.com", false).await?;
	let admin = signed_in(&people, "admin@example.com", true).await?;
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

	let temp = Temp::new();
	let commanders = commander(&temp);
	let files = Files::new(&galaxy.environment(DEPLOYMENT).await?);
	let build = |enabled| {
		let metrics = SearchMetrics::new();
		let reader = Some(galaxy.clone());
		let public = PublicSearch::new(
			files.config(enabled, &roomy()),
			reader.clone(),
			metrics.clone(),
		);
		let options = dashboard::Options {
			accounts: Some(accounts.clone()),
			search_metrics: metrics,
			public_search: Some(public.clone()),
			..Default::default()
		};
		(
			all_routes(&commanders, None, reader, None, &options).unwrap(),
			public,
		)
	};
	let ((off, _), (on, public)) = (build(false), build(true));
	public.refresh().await;

	let bearer = format!("Bearer {READER}");
	// Nobody, a visitor who claims to be someone, a user, an administrator, and a tool
	// of the owner such as the MCP server.
	let callers = [
		vec![("origin", ORIGIN)],
		vec![
			("authorization", "Bearer wrong"),
			("cookie", "owner=1"),
			("origin", ORIGIN),
		],
		vec![("cookie", user.as_str()), ("origin", ORIGIN)],
		vec![("cookie", admin.as_str()), ("origin", ORIGIN)],
		vec![("authorization", bearer.as_str()), ("origin", ORIGIN)],
	];
	let expensive = json!({"center": [0, 0, 0], "radius_ly": 500, "limit": 100,
		"filter": {"technology_broker_type": "guardian"}});
	let personal = json!({});
	for (path, query, expected) in [
		(
			format!("{OWNER}/stations"),
			Some(&expensive),
			[401, 401, 401, 401, 200],
		),
		(
			format!("{OWNER}/systems"),
			Some(&personal),
			[401, 401, 401, 401, 200],
		),
		(
			format!("{DASHBOARD}/stations"),
			Some(&expensive),
			[401, 401, 200, 200, 401],
		),
		(
			format!("{DASHBOARD}/systems"),
			Some(&personal),
			[401, 401, 200, 200, 401],
		),
		(
			format!("{DASHBOARD}/names"),
			Some(&json!({"prefix": "po"})),
			[401, 401, 200, 200, 401],
		),
		(
			"/v1/galaxy/system/10477373803".into(),
			None,
			[401, 401, 200, 200, 401],
		),
		(
			"/v1/commander/context".into(),
			None,
			[401, 401, 401, 401, 200],
		),
		(
			"/v1/dashboard/commander/context".into(),
			None,
			[401, 401, 200, 200, 401],
		),
		(
			"/v1/commander/expeditions".into(),
			None,
			[401, 401, 401, 401, 200],
		),
		(
			"/v1/commander/expeditions/trail".into(),
			None,
			[401, 401, 401, 401, 404],
		),
		(
			"/v1/commander/vouchers".into(),
			None,
			[401, 401, 401, 401, 200],
		),
		(
			"/v1/commander/crime-debts".into(),
			None,
			[401, 401, 401, 401, 200],
		),
		(
			"/v1/commander/trades".into(),
			None,
			[401, 401, 401, 401, 200],
		),
		(
			"/v1/dashboard/commander/expeditions".into(),
			None,
			[401, 401, 200, 200, 401],
		),
		(
			"/v1/dashboard/commander/expeditions/trail".into(),
			None,
			[401, 401, 404, 404, 401],
		),
		("/v1/commanders".into(), None, [401, 401, 401, 401, 200]),
		// Enabling visitor searches neither enables background jobs nor grants
		// access to them. Only the administrator can see that they are disabled.
		(
			crate::deep_searches::PATH.into(),
			None,
			[401, 401, 403, 200, 401],
		),
		(
			crate::deep_searches::PATH.into(),
			Some(&json!({"kind": "systems", "request": {"center": [0, 0, 0]}})),
			[401, 401, 403, 404, 401],
		),
		(
			"/v1/dashboard/galaxy/search-requests".into(),
			None,
			[401, 401, 403, 200, 401],
		),
		(REPORT.into(), None, [401, 401, 403, 200, 401]),
	] {
		for (router, mode) in [(&off, "off"), (&on, "on")] {
			let found = statuses(router, &path, query, &callers).await;
			assert_eq!(found, expected, "{path} with public search {mode}");
		}
	}

	// With the same approved question everybody gets the same answer.
	let query = json!({"center": [1, 0, 0], "limit": 5,
		"filter": {"services": ["technology_broker"]}});
	let path = format!("{PUBLIC}/stations");
	assert_eq!(
		statuses(&off, &path, Some(&query), &callers).await,
		[404; 5]
	);
	let mut answers = Vec::new();
	for headers in &callers {
		let (status, answer) = post_json(&on, &path, headers, &query).await;
		assert_eq!(status, StatusCode::OK, "{answer}");
		answers.push(answer);
	}
	answers.dedup();
	let [public_answer] = answers.as_slice() else {
		panic!("different answers: {answers:?}");
	};
	assert_eq!(public_answer["rows"][0]["name"], "Port");
	assert_eq!(public_answer["search_complete"], true);
	assert_eq!(public_answer["center_ly"], json!([1.0, 0.0, 0.0]));

	// The owner's own answer adds the journal, and the public one is the rest of it.
	let tool = [("authorization", bearer.as_str())];
	let (_, mut own) = post_json(&on, &format!("{OWNER}/stations"), &tool, &query).await;
	let broker = own["rows"][0]
		.as_object_mut()
		.and_then(|row| row.remove("technology_broker"))
		.expect("what the journal says");
	assert_eq!(broker["type"], "guardian");
	let own_fields = own.as_object_mut().expect("an answer");
	assert!(own_fields.remove("technology_broker_reports").is_some());
	assert_eq!(own, *public_answer);

	for headers in &callers {
		let (status, answer) = post_json(&on, &path, headers, &expensive).await;
		assert_eq!(
			(status, &answer["reason"]),
			(StatusCode::BAD_REQUEST, &json!("needs_private_data"))
		);
	}
	// A valid account session or reader credential cannot make public body
	// searches acquire private analysis evidence.
	let hidden = json!({"center": [0,0,0], "limit": 3, "filter": {"hide_completed": true}});
	for headers in &callers {
		let (status, answer) = post_json(&on, &format!("{PUBLIC}/bodies"), headers, &hidden).await;
		assert_eq!(
			(status, &answer["reason"]),
			(StatusCode::BAD_REQUEST, &json!("needs_private_data"))
		);
		assert!(answer.get("analyzed_genera_reports").is_none());
	}
	let (_, counted) = {
		let request = Request::get("/v1/dashboard/galaxy/search-requests")
			.header(header::COOKIE, &admin)
			.body(Body::empty())?;
		read_json(send(&on, request).await).await
	};
	let stations = counted["foreground"]["kinds"].as_array().unwrap();
	let stations = stations
		.iter()
		.find(|kind| kind["kind"] == "stations")
		.unwrap();
	assert_eq!(
		stations["outcomes"]["complete"],
		5 + 3 + 1,
		"refusals don't count"
	);

	// Another index ends the proof with the next look at the database.
	sqlx::raw_sql("DROP INDEX galaxy.system_cell")
		.execute(&mut db)
		.await?;
	public.refresh().await;
	let (status, answer) = post_json(&on, &path, &[], &query).await;
	assert_eq!(
		(status, &answer["reason"]),
		(StatusCode::FORBIDDEN, &json!("not_proven"))
	);
	pool.close().await;
	Ok(())
}
