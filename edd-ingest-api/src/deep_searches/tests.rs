//! Real searches in the background, in a galaxy where every name takes a while to read.
use super::*;
use crate::{
	accounts_tests::{ORIGIN, accounts, signed_in},
	dashboard,
	database::DEEP_SEARCH,
	tests::{Temp, query_test_app, typed_galaxy},
};
use axum::{
	body::{Body, to_bytes},
	http::{Method, Request, header},
};
use edd_test_support::{IsolatedDatabase, IsolatedPostgres, TestDatabase};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

const LOGIN: &str = "deep_reader";
/// The parts are far shorter than the whole search.
const LIMITS: Limits = Limits {
	work: Duration::from_secs(40),
	part: Duration::from_millis(450),
	most_part: Duration::from_secs(4),
	quiet: Duration::from_millis(200),
	..Limits::USUAL
};

#[test]
fn settings_are_finite_and_apart_from_archives() {
	let read = |settings: Value| serde_json::from_value::<Settings>(settings);
	let settings = read(json!({"directory": "deep"})).unwrap();
	let settings = settings.rebased(path::Path::new("/srv/edda"));
	let data = path::Path::new("/srv/edda/data");
	let limits = settings.validate([data]).unwrap();
	assert_eq!(limits.work, Duration::from_secs(600));
	assert_eq!(limits.keep, TimeDelta::days(7));
	for inside in ["/srv/edda/deep", "/srv/edda", "/srv/edda/deep/data"] {
		let refused = settings.validate([data, path::Path::new(inside)]);
		assert!(refused.is_err(), "{inside}");
	}
	for refused in [
		json!({"directory": "x", "minutes": 0}),
		json!({"directory": "x", "minutes": 61}),
		json!({"directory": "x", "keep_days": 0}),
		json!({"directory": "x", "keep_days": 91}),
	] {
		assert!(read(refused).unwrap().validate([]).is_err());
	}
	read(json!({})).unwrap_err();
	read(json!({"directory": "x", "for_everybody": true})).unwrap_err();
}

#[cfg(unix)]
#[test]
fn a_directory_alias_cannot_put_searches_in_a_commander_archive() -> Result<()> {
	let temp = tempfile::tempdir()?;
	let archive = temp.path().join("commanders");
	let alias = temp.path().join("alias");
	std::fs::create_dir(&archive)?;
	std::os::unix::fs::symlink(&archive, &alias)?;
	let settings = Settings {
		directory: alias.join("jobs"),
		minutes: 10,
		keep_days: 7,
	};
	assert!(settings.validate([archive.as_path()]).is_err());
	assert!(!archive.join("jobs").exists());
	Ok(())
}

/// Places and prices of the only markets. The farthest pays the most.
const MARKETS: [(u64, f64, i32); 7] = [
	(1, 8.0, 500),
	(2, 25.0, 400),
	(3, 40.0, 300),
	(4, 60.0, 450),
	(5, 90.0, 350),
	(6, 130.0, 100),
	(7, 190.0, 9000),
];

struct Fixture {
	server: IsolatedPostgres,
	database: IsolatedDatabase,
	/// On another server, so that a sign-in changes nothing about the galaxy.
	people: TestDatabase,
	accounts: Accounts,
	admin: Uuid,
	files: tempfile::TempDir,
	temp: Temp,
	stop: watch::Sender<bool>,
	foreground: GalaxyReader,
}

impl Fixture {
	async fn new() -> Result<Self> {
		let server = IsolatedPostgres::start().await?;
		let database = server.create_database().await?;
		let mut db = database.connect().await?;
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {LOGIN} LOGIN")))
			.execute(&mut db)
			.await?;
		let at = "2026-01-02T00:00:00Z";
		let systems = MARKETS.map(|(id, x, price)| {
			json!({"id64": id, "name": format!("Star {id}"), "date": at, "population": id,
				"coords": {"x": x, "y": 0, "z": 0},
				"stations": [{"id": 100 + id, "name": format!("Port {id}"), "type": "Coriolis Starport",
					"updateTime": at, "distanceToArrival": 50.0, "services": ["Dock", "Market"],
					"landingPads": {"small": 1, "medium": 1, "large": 1},
					"market": {"updateTime": at, "commodities": [{"symbol": "Gold", "name": "Gold",
						"commodityId": 1, "category": "Metals", "buyPrice": 0, "sellPrice": price,
						"supply": 0, "demand": 500}]}}]})
		});
		typed_galaxy(&mut db, database.connect().await?, LOGIN, &systems).await?;
		sqlx::raw_sql(
			"CREATE OR REPLACE FUNCTION galaxy.system_name(address bigint, region smallint, name text)
			RETURNS text LANGUAGE plpgsql VOLATILE AS $$ BEGIN
				PERFORM pg_sleep(0.3);
				RETURN name;
			END $$",
		)
		.execute(&mut db)
		.await?;
		sqlx::raw_sql("VACUUM ANALYZE").execute(&mut db).await?;
		drop(db);
		let (people, accounts) = accounts().await?;
		signed_in(&people, "admin@example.com", true).await?;
		let admin = account(&people, "admin@example.com").await?;
		let options = database.options().username(LOGIN);
		let pool = PgPoolOptions::new()
			.max_connections(2)
			.connect_with(options.options([("default_transaction_read_only", "on")]))
			.await?;
		Ok(Self {
			server,
			database,
			people,
			accounts,
			admin,
			files: tempfile::tempdir()?,
			temp: Temp::new(),
			stop: watch::channel(false).0,
			foreground: GalaxyReader::from(pool),
		})
	}

	fn start(&self, limits: Limits) -> DeepSearches {
		let settings = Settings {
			directory: self.files.path().join("jobs"),
			minutes: 1,
			keep_days: 1,
		};
		let options = self.database.options().username(LOGIN);
		let sources = Sources {
			accounts: self.accounts.clone(),
			commanders: query_test_app(&self.temp).into(),
			foreground: self.foreground.clone(),
			reader: GalaxyReader::unaudited_for_deep_searches(options),
		};
		DeepSearches::start(&settings, limits, sources, self.stop.subscribe()).unwrap()
	}

	async fn change(&self, sql: &'static str) -> Result<()> {
		let mut db = self.database.connect().await?;
		sqlx::raw_sql(sql).execute(&mut db).await?;
		Ok(())
	}

	/// The answer of one search without any interruption.
	async fn reference(&self, request: &Value) -> Value {
		let mut db = self.foreground.connect().await.unwrap().unwrap();
		let app = query_test_app(&Temp::new());
		let body = request.to_string();
		let time = Duration::from_secs(30);
		let part = galaxy::part(
			&mut db,
			Ok(&app),
			SearchKind::Markets,
			body.as_bytes(),
			None,
			time,
		);
		let (answer, left) = part.await;
		assert!(left.is_none());
		answer.expect("a whole answer")
	}

	async fn submit(&self, deep: &DeepSearches, kind: &str, request: Value) -> Value {
		let asked = Submission {
			kind: kind.into(),
			request,
			view: json!({"mode": kind}),
		};
		let (search, is_new) = deep.submit(self.admin, None, asked).await.unwrap();
		assert!(is_new);
		search
	}

	async fn read(&self, deep: &DeepSearches, search: &Value) -> Value {
		let (id, account) = (name(search), self.admin);
		let found = deep.with(move |book| book.read(account, &id)).await;
		found.unwrap().unwrap()
	}

	/// Follows a search until something is true of it, and answers it with every radius
	/// that it had on the way.
	async fn until(
		&self,
		deep: &DeepSearches,
		search: &Value,
		done: impl Fn(&Value) -> bool,
	) -> (Value, Vec<f64>) {
		let mut radii = Vec::new();
		let follow = async {
			loop {
				let found = self.read(deep, search).await;
				let radius = found["searched_radius_ly"].as_f64().unwrap();
				if radii.last() != Some(&radius) {
					radii.push(radius);
				}
				if done(&found) {
					return found;
				}
				tokio::time::sleep(Duration::from_millis(10)).await;
			}
		};
		let found = tokio::time::timeout(Duration::from_secs(30), follow).await;
		(found.expect("in time"), radii)
	}

	async fn end(mut self) -> Result<()> {
		self.stop.send_replace(true);
		self.database.wait_until_gone(DEEP_SEARCH).await?;
		self.server.stop().await
	}
}

async fn account(people: &TestDatabase, email: &str) -> Result<Uuid> {
	let mut db = people.connect().await?;
	let id = sqlx::query_scalar("SELECT id FROM edd_account.account WHERE email = $1");
	Ok(id.bind(email).fetch_one(&mut db).await?)
}

fn name(search: &Value) -> String {
	search["id"].as_str().unwrap().to_owned()
}

fn gold(radius: u32) -> Value {
	// Offers of nothing are in no index, so only a walk over all stations finds the best.
	json!({"center": [0, 0, 0], "radius_ly": radius, "limit": 3,
		"filter": {"commodity": "gold", "side": "sell", "min_quantity": 0}})
}

fn is_over(found: &Value) -> bool {
	found["state"] == "complete" || found["state"] == "stopped"
}

/// Some of it is done, and the best is still to come.
fn is_under_way(found: &Value) -> bool {
	let radius = found["searched_radius_ly"].as_f64().unwrap();
	assert!(radius < 190.0, "too late: {found}");
	found["state"] == "running" && radius > 0.0
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_late_winner_is_found_while_others_write() -> Result<()> {
	let fixture = Fixture::new().await?;
	let deep = fixture.start(LIMITS);
	let request = gold(300);
	let reference = fixture.reference(&request).await;
	assert_eq!(reference["rows"][0]["name"], "Port 7", "{reference}");
	assert_eq!(reference["rows"].as_array().unwrap().len(), 3);

	let asked = std::time::Instant::now();
	let search = fixture.submit(&deep, "markets", request.clone()).await;
	assert!(
		asked.elapsed() < Duration::from_secs(1),
		"nobody waits for it"
	);
	let (begun, _) = fixture.until(&deep, &search, is_under_way).await;
	assert_ne!(begun["answer"]["rows"][0]["name"], "Port 7", "{begun}");
	assert_eq!(begun["answer"]["search_complete"], false);

	// The winner gets worse, a better one appears, and others write all the time.
	fixture
		.change(
			"UPDATE galaxy.market SET sell_price = 1 WHERE station_id = 107;
			UPDATE galaxy.market SET sell_price = 20000 WHERE station_id = 101",
		)
		.await?;
	let writes = async {
		loop {
			let write = "UPDATE galaxy.system SET population = population + 1 WHERE address = 3";
			fixture.change(write).await.unwrap();
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	};
	// Other searches have their connections, also both at once.
	let others = async {
		let body = br#"{"center": [8, 0, 0], "radius_ly": 5, "limit": 1}"#;
		let time = Duration::from_secs(4);
		let one = || {
			galaxy::repeat(
				&fixture.foreground,
				SearchKind::Systems,
				body,
				[8.0, 0.0, 0.0],
				time,
			)
		};
		let found = tokio::join!(one(), one());
		assert_eq!(found, (StatusCode::OK, StatusCode::OK));
		let now = fixture.read(&deep, &search).await;
		assert_eq!(now["state"], "running", "beside a deep search");
		std::future::pending::<()>().await;
	};
	let (found, radii) = tokio::select! {
		() = writes => unreachable!(),
		() = others => unreachable!(),
		found = fixture.until(&deep, &search, is_over) => found,
	};
	assert_eq!(found["state"], "complete", "{found}");
	assert!(radii.len() >= 3, "in several parts: {radii:?}");
	assert!(radii.is_sorted());
	assert_eq!(
		found["answer"]["rows"], reference["rows"],
		"from one moment"
	);
	assert_eq!(found["answer"]["searched_radius_ly"], 300.0);
	assert_eq!(
		found["answer"]["center_context"]["kind"],
		"explicit_coordinates"
	);
	assert_eq!(found["data_at"], begun["data_at"]);
	assert_eq!(found["can_resume"], false);
	fixture.database.wait_until_gone(DEEP_SEARCH).await?;

	// The same again reads the data of now, and the earlier results stay.
	let (id, admin) = (name(&search), fixture.admin);
	let rerun = deep.queue(admin, move |book| book.rerun(admin, &id)).await;
	let (again, is_new) = rerun.unwrap();
	assert!(is_new);
	let (again, _) = fixture.until(&deep, &again, is_over).await;
	assert_eq!(again["answer"]["rows"][0]["name"], "Port 1", "{again}");
	assert!(again["data_at"].as_str() > found["data_at"].as_str());
	assert_eq!(fixture.read(&deep, &search).await, found);

	// The nearest are known long before the whole radius is searched.
	let nearest = json!({"center": [0, 0, 0], "radius_ly": 90_000, "limit": 1});
	let nearest = fixture.submit(&deep, "systems", nearest).await;
	let (nearest, _) = fixture.until(&deep, &nearest, is_over).await;
	assert_eq!(nearest["state"], "complete");
	assert!(
		nearest["searched_radius_ly"].as_f64().unwrap() < 100.0,
		"{nearest}"
	);
	fixture.end().await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_stopped_search_holds_nothing_and_goes_on_with_the_same_data() -> Result<()> {
	let fixture = Fixture::new().await?;
	let deep = fixture.start(LIMITS);
	let request = gold(300);
	let reference = fixture.reference(&request).await;
	let search = fixture.submit(&deep, "markets", request.clone()).await;
	let admin = fixture.admin;
	let stop = async || {
		fixture.until(&deep, &search, is_under_way).await;
		let stopped = deep
			.act(admin, name(&search), move |book, id| book.stop(admin, id))
			.await;
		fixture.database.wait_until_gone(DEEP_SEARCH).await.unwrap();
		stopped.unwrap()
	};
	let resume = async || {
		let resumed = deep.act(admin, name(&search), move |book, id| book.resume(admin, id));
		resumed.await.unwrap();
	};
	let stopped = stop().await;
	assert_eq!(
		(&stopped["state"], &stopped["reason"]),
		(&json!("stopped"), &json!("canceled"))
	);
	assert_eq!(stopped["can_resume"], true);
	let partial = fixture.read(&deep, &search).await["answer"].clone();
	assert_eq!(partial["search_complete"], false);
	assert_ne!(partial["rows"], json!([]));

	// Nothing was written, so this is the same search.
	resume().await;
	let (whole, radii) = fixture.until(&deep, &search, is_over).await;
	assert_eq!(whole["state"], "complete", "{whole}");
	assert!(
		radii[0] >= stopped["searched_radius_ly"].as_f64().unwrap(),
		"not again"
	);
	assert_eq!(whole["answer"]["rows"], reference["rows"]);

	// Any write, also one that has nothing to do with it, ends that.
	let mut other = request;
	other["limit"] = json!(4);
	let search = fixture.submit(&deep, "markets", other).await;
	fixture.until(&deep, &search, is_under_way).await;
	let id = name(&search);
	deep.act(admin, id.clone(), move |book, id| book.stop(admin, id))
		.await
		.unwrap();
	let partial = fixture.read(&deep, &search).await["answer"].clone();
	fixture
		.change("CREATE TABLE public.unrelated (id int)")
		.await?;
	deep.act(admin, id, move |book, id| book.resume(admin, id))
		.await
		.unwrap();
	let (found, _) = fixture.until(&deep, &search, is_over).await;
	assert_eq!(found["reason"], "data_changed", "{found}");
	assert_eq!(found["answer"], partial, "what it had is still there");
	assert_eq!(found["can_resume"], false);
	fixture.end().await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_search_ends_when_it_has_to() -> Result<()> {
	let fixture = Fixture::new().await?;
	let deep = fixture.start(LIMITS);
	// Somebody waits for a table, and gets it after the part that runs.
	let search = fixture.submit(&deep, "markets", gold(300)).await;
	fixture.until(&deep, &search, is_under_way).await;
	fixture
		.change("BEGIN; LOCK TABLE galaxy.station IN ACCESS EXCLUSIVE MODE; COMMIT")
		.await?;
	let (found, _) = fixture.until(&deep, &search, is_over).await;
	assert_eq!(found["reason"], "gave_way", "{found}");
	assert_eq!(found["answer"]["search_complete"], false);

	// Whoever asked is no administrator anymore.
	let search = fixture.submit(&deep, "markets", gold(299)).await;
	fixture.until(&deep, &search, is_under_way).await;
	let mut people = fixture.people.connect().await?;
	sqlx::raw_sql("UPDATE edd_account.account SET is_admin = false")
		.execute(&mut people)
		.await?;
	let (found, _) = fixture.until(&deep, &search, is_over).await;
	assert_eq!(found["reason"], "not_allowed", "{found}");
	fixture.database.wait_until_gone(DEEP_SEARCH).await?;
	sqlx::raw_sql("UPDATE edd_account.account SET is_admin = true")
		.execute(&mut people)
		.await?;

	// The time is up before the end.
	let brief = Limits {
		work: Duration::from_millis(900),
		..LIMITS
	};
	fixture.stop.send_replace(true);
	closed(deep).await;
	fixture.stop.send_replace(false);
	let deep = fixture.start(brief);
	let search = fixture.submit(&deep, "markets", gold(298)).await;
	let (found, _) = fixture.until(&deep, &search, is_over).await;
	assert_eq!(found["reason"], "time_limit", "{found}");

	// The API ends. What had begun is partial, and what waited runs after the start.
	fixture.stop.send_replace(true);
	closed(deep).await;
	fixture.stop.send_replace(false);
	let deep = fixture.start(LIMITS);
	let running = fixture.submit(&deep, "markets", gold(297)).await;
	fixture.until(&deep, &running, is_under_way).await;
	let nearest = json!({"center": [0, 0, 0], "radius_ly": 50, "limit": 1});
	let waiting = fixture.submit(&deep, "systems", nearest).await;
	assert_eq!(
		(&waiting["state"], &waiting["ahead_in_queue"]),
		(&json!("queued"), &json!(1))
	);
	fixture.stop.send_replace(true);
	closed(deep).await;
	fixture.database.wait_until_gone(DEEP_SEARCH).await?;
	fixture.stop.send_replace(false);
	let deep = fixture.start(LIMITS);
	let found = fixture.read(&deep, &running).await;
	assert_eq!(
		(&found["state"], &found["reason"]),
		(&json!("stopped"), &json!("restarted"))
	);
	assert_ne!(found["answer"]["rows"], json!([]));
	assert_eq!(found["can_resume"], false);
	let (found, _) = fixture.until(&deep, &waiting, is_over).await;
	assert_eq!(found["state"], "complete", "{found}");
	fixture.end().await
}

/// Until the worker is gone, and with it the lock of the directory.
async fn closed(deep: DeepSearches) {
	let left = Arc::downgrade(&deep.0);
	drop(deep);
	while left.strong_count() > 0 {
		tokio::time::sleep(Duration::from_millis(5)).await;
	}
}

/// The dashboard with accounts, and somebody who sends requests to it.
struct Site {
	fixture: Fixture,
	deep: DeepSearches,
	routes: Router,
	admin: String,
}

/// A request header that says who asks.
type Who<'a> = Option<(&'a str, &'a str)>;

async fn send(
	routes: &Router,
	(method, path): (&Method, &str),
	who: Who<'_>,
	body: &Value,
) -> (u16, Value) {
	let mut request = Request::builder()
		.method(method)
		.uri(path)
		.header(header::HOST, "app.example.com")
		.header(header::ORIGIN, ORIGIN);
	if let Some((name, value)) = who {
		request = request.header(name, value);
	}
	let body = if method == Method::POST {
		Body::from(body.to_string())
	} else {
		Body::empty()
	};
	let response = routes.clone().oneshot(request.body(body).unwrap());
	let response = response.await.unwrap();
	assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
	let status = response.status().as_u16();
	let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
	(status, serde_json::from_slice(&body).unwrap_or_default())
}

impl Site {
	async fn new() -> Result<Self> {
		let fixture = Fixture::new().await?;
		let deep = fixture.start(LIMITS);
		let accounts = Some(fixture.accounts.clone());
		Ok(Self {
			routes: Self::routes(&dashboard::Options {
				accounts,
				deep_searches: Some(deep.clone()),
				..Default::default()
			}),
			// As in `signed_in`, for the administrator of the fixture.
			admin: format!("__Host-eddington_session={}BBA", "A".repeat(40)),
			fixture,
			deep,
		})
	}

	fn routes(options: &dashboard::Options) -> Router {
		let app = query_test_app(&Temp::new());
		dashboard::router_with_options(app, None, None, options).unwrap()
	}

	async fn ask(&self, method: &Method, path: &str, body: &Value) -> (u16, Value) {
		let admin = Some(("cookie", self.admin.as_str()));
		send(&self.routes, (method, path), admin, body).await
	}
}

fn nearest() -> Value {
	json!({"kind": "systems", "request": {"center": [0, 0, 0], "radius_ly": 50, "limit": 1},
		"view": {"mode": "systems"}})
}

/// Every request that there is, those about one search last.
fn requests(search: &Value) -> [(Method, String); 7] {
	let one = format!("{PATH}/{}", name(search));
	[
		(Method::GET, PATH.to_owned()),
		(Method::POST, PATH.to_owned()),
		(Method::GET, one.clone()),
		(Method::POST, format!("{one}/stop")),
		(Method::POST, format!("{one}/resume")),
		(Method::POST, format!("{one}/rerun")),
		(Method::DELETE, one),
	]
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn only_an_administrator_has_deep_searches() -> Result<()> {
	let site = Site::new().await?;
	let user = signed_in(&site.fixture.people, "user@example.com", false).await?;
	let user = Some(("cookie", user.as_str()));
	let (status, search) = site.ask(&Method::POST, PATH, &nearest()).await;
	assert_eq!((status, &search["is_new"]), (202, &json!(true)), "{search}");
	let token = format!("Bearer {}", galaxy::test_routes::READER);
	let token = Some(("authorization", token.as_str()));
	for (method, path) in &requests(&search) {
		for (who, expected) in [(None, 401), (token, 401), (user, 403)] {
			let (status, answer) = send(&site.routes, (method, path), who, &nearest()).await;
			assert_eq!(status, expected, "{method} {path} {who:?}");
			assert!(!answer.to_string().contains("center"), "{answer}");
		}
	}

	// Another administrator has none of these, and learns nothing.
	let mut people = site.fixture.people.connect().await?;
	sqlx::raw_sql("UPDATE edd_account.account SET is_admin = true")
		.execute(&mut people)
		.await?;
	let (status, list) = send(&site.routes, (&Method::GET, PATH), user, &Value::Null).await;
	assert_eq!((status, &list["searches"]), (200, &json!([])));
	for (method, path) in &requests(&search)[2..] {
		let (status, answer) = send(&site.routes, (method, path), user, &Value::Null).await;
		assert_eq!(status, 404, "{method} {path}");
		assert_eq!(answer, json!({"error": "deep_search_not_found"}));
	}

	// Where nobody signs in, nobody is known to be an administrator.
	for trusted_devices in [true, false] {
		let routes = Site::routes(&dashboard::Options {
			trusted_devices,
			deep_searches: Some(site.deep.clone()),
			..Default::default()
		});
		for (method, path) in &requests(&search) {
			let (status, answer) = send(&routes, (method, path), token, &nearest()).await;
			assert_eq!(status, 403, "{method} {path}");
			assert_eq!(answer, json!({"error": "owner_unverified"}));
		}
	}
	let (found, _) = (site.fixture).until(&site.deep, &search, is_over).await;
	assert_eq!(found["state"], "complete", "none of this changed it");
	site.fixture.end().await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_request_is_checked_before_it_is_kept() -> Result<()> {
	let site = Site::new().await?;
	let (get, post) = (&Method::GET, &Method::POST);
	for (kind, request, status, code) in [
		(
			"hotspots",
			json!({"filter": {"mineral": "platinum"}}),
			400,
			"unsupported_search",
		),
		(
			"systems",
			json!({"filter": {"max_age_hours": 5}}),
			400,
			"relative_time",
		),
		(
			"bodies",
			json!({"filter": {"hide_completed": true}}),
			400,
			"private_evidence",
		),
		(
			"systems",
			json!({"center": [0, 0, 0], "limit": 101}),
			400,
			"refused",
		),
		(
			"systems",
			json!({"center": [0, 0, 0], "filter": {"nonsense": 1}}),
			400,
			"refused",
		),
		(
			"markets",
			json!({"center": [0, 0, 0], "filter": {"commodity": "no such thing"}}),
			400,
			"refused",
		),
		("systems", json!({"near_system": "Nowhere"}), 400, "refused"),
		(
			"systems",
			json!({"near_system": "x".repeat(4096)}),
			400,
			"invalid_deep_search",
		),
		// The commander has not been anywhere.
		("systems", json!({}), 409, "center_unavailable"),
		("nonsense", json!({}), 404, "no_such_search"),
	] {
		let submission = json!({"kind": kind, "request": request});
		let (found, answer) = site.ask(post, PATH, &submission).await;
		assert_eq!(found, status, "{answer}");
		let codes = [&answer["error"], &answer["reason"]].map(|code| code.as_str().unwrap_or(""));
		assert!(
			codes.iter().any(|found| found.starts_with(code)),
			"{answer}"
		);
	}
	let mut too_much = nearest();
	too_much["view"] = json!({"x": "x".repeat(3000)});
	assert_eq!(site.ask(post, PATH, &too_much).await.0, 400);
	let mut much_too_much = nearest();
	much_too_much["view"] = json!({"x": "x".repeat(9000)});
	assert_eq!(site.ask(post, PATH, &much_too_much).await.0, 413);
	let unknown = format!("{PATH}?commander=unknown");
	assert_eq!(site.ask(post, &unknown, &nearest()).await.0, 404);
	let (_, list) = site.ask(get, PATH, &Value::Null).await;
	assert_eq!(list["searches"], json!([]), "nothing of these is kept");

	let (status, search) = site.ask(post, PATH, &nearest()).await;
	assert_eq!(status, 202, "{search}");
	let filter = search["request"]["filter"].as_object().unwrap();
	assert!(filter.len() > 3, "every default is written out: {search}");
	(site.fixture).until(&site.deep, &search, is_over).await;
	let (_, list) = site.ask(get, PATH, &Value::Null).await;
	assert_eq!(list["status"], "available");
	assert_eq!(list["searches"][0]["state"], "complete", "{list}");
	assert_eq!(
		list["searches"][0].get("answer"),
		None,
		"only one at a time has it"
	);
	let one = format!("{PATH}/{}", name(&search));
	let (_, found) = site.ask(get, &one, &Value::Null).await;
	assert_eq!(found["answer"]["rows"][0]["name"], "Star 1", "{found}");
	assert_eq!(found["view"], json!({"mode": "systems"}));
	assert_eq!(site.ask(&Method::DELETE, &one, &Value::Null).await.0, 204);
	assert_eq!(site.ask(get, &one, &Value::Null).await.0, 404);

	// The place of a name is found once.
	let mut named = nearest();
	named["request"] = json!({"near_system": "Star 2", "radius_ly": 1, "limit": 1});
	let (status, named) = site.ask(post, PATH, &named).await;
	assert_eq!(status, 202, "{named}");
	assert_eq!(named["request"]["center"], json!([25.0, 0.0, 0.0]));
	let (found, _) = (site.fixture).until(&site.deep, &named, is_over).await;
	assert_eq!(found["answer"]["center_context"]["system"], "Star 2");
	site.fixture.end().await
}

#[tokio::test]
async fn without_their_table_there_are_none() {
	let app = query_test_app(&Temp::new());
	let routes = dashboard::router(app, None, None);
	let token = format!("Bearer {}", galaxy::test_routes::READER);
	let send = async |method: Method, path: &str| {
		let body = if method == Method::POST { "{}" } else { "" };
		let request = Request::builder()
			.method(method)
			.uri(path)
			.header(header::AUTHORIZATION, &token);
		let request = request.body(Body::from(body)).unwrap();
		let response = routes.clone().oneshot(request).await.unwrap();
		let status = response.status();
		let body = to_bytes(response.into_body(), 4096).await.unwrap();
		(status, serde_json::from_slice::<Value>(&body).unwrap())
	};
	let (status, answer) = send(Method::GET, PATH).await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(answer, json!({"status": "disabled", "searches": []}));
	let (status, answer) = send(Method::POST, PATH).await;
	assert_eq!(status, StatusCode::NOT_FOUND);
	assert_eq!(answer, json!({"error": "deep_searches_disabled"}));
}
