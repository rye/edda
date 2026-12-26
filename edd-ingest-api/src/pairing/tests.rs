use super::*;
use crate::{
	Credentials,
	accounts_tests::{ORIGIN, accounts, signed_in},
	dashboard,
	startup::all_routes,
	tests::{Temp, batch, rec},
};
use anyhow::ensure;
use axum::{Router, body::Body, http::StatusCode};
use edd_test_support::TestDatabase;
use tower::ServiceExt;
use uuid::Uuid;

pub(super) const READER: &str = "synthetic-reader-audience-token";
pub(super) const TOKEN_FILE: &str = "synthetic-collector-token-file";

pub(super) struct Setup {
	database: TestDatabase,
	accounts: Accounts,
	pub(super) directory: Temp,
	cookie: String,
	pub(super) router: Router,
	/// The API runs until this is dropped.
	running: tokio::sync::watch::Sender<bool>,
}

pub(super) struct Answer(pub(super) StatusCode, pub(super) Value);

impl Answer {
	fn is(&self, status: u16, code: &str) -> bool {
		self.0 == status && self.1["error"] == code
	}

	fn status(&self) -> &str {
		self.1["status"].as_str().unwrap_or_default()
	}

	fn commander(&self) -> Result<String> {
		let id = self.1["commander"].as_str();
		Ok(id.with_context(|| self.1.to_string())?.to_owned())
	}
}

impl Setup {
	pub(super) async fn new() -> Result<Self> {
		let (database, accounts) = accounts().await?;
		let cookie = signed_in(&database, "user@example.com", false).await?;
		let mut setup = Self {
			database,
			accounts,
			directory: Temp::new(),
			cookie,
			router: Router::new(),
			running: tokio::sync::watch::channel(false).0,
		};
		setup.start().await?;
		Ok(setup)
	}

	/// Starts the API again, which reads its data from the directory.
	async fn start(&mut self) -> Result<()> {
		// The old one still holds the journals.
		self.router = Router::new();
		let (running, shutdown) = tokio::sync::watch::channel(false);
		let opening = Opening {
			credentials: Credentials::new(TOKEN_FILE, READER, None, false)?,
			freshness: None,
			galaxy: None,
			shutdown,
		};
		let main = CommanderSettings {
			name: Some("Main".into()),
			collector_id: "game-pc".into(),
			data_dir: self.directory.0.clone(),
			token_file: PathBuf::new(),
			interest_token_file: None,
			commander_sql_config: None,
			journal_parser_version: None,
		};
		let commanders = opening.open(vec![(CommanderId::new("local")?, main)]);
		let commanders = commanders.await?;
		let root = self.directory.0.join("commanders");
		let accounts = self.accounts.clone();
		let pairing = Pairing::new(accounts, commanders.clone(), opening, root, None);
		pairing.open().await?;
		let options = dashboard::Options {
			accounts: Some(self.accounts.clone()),
			..Default::default()
		};
		self.router = all_routes(&commanders, None, None, Some(pairing), &options)?
			.merge(self.accounts.routes());
		self.running = running;
		Ok(())
	}

	async fn send(&self, request: axum::http::Request<Body>) -> Result<Answer> {
		let response = self.router.clone().oneshot(request).await?;
		let status = response.status();
		let bytes = to_bytes(response.into_body(), 1 << 20).await?;
		let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
		Ok(Answer(status, body))
	}

	async fn post(&self, path: &str, token: &str, body: &Value) -> Result<Answer> {
		let request = Request::post(path)
			.header("authorization", format!("Bearer {token}"))
			.header("content-type", "application/json");
		self.send(request.body(body.to_string().into())?).await
	}

	pub(super) async fn read(&self, path: &str, token: &str) -> Result<Answer> {
		let request = Request::get(path).header("authorization", format!("Bearer {token}"));
		self.send(request.body(Body::empty())?).await
	}

	/// What the signed-in user does.
	pub(super) async fn user(&self, method: &str, path: &str, body: &Value) -> Result<Answer> {
		let request = Request::builder()
			.method(method)
			.uri(path)
			.header("host", "app.example.com")
			.header("origin", ORIGIN)
			.header("cookie", &self.cookie)
			.header("content-type", "application/json");
		self.send(request.body(body.to_string().into())?).await
	}

	/// The credential of a collector that the user approves.
	async fn pair(&self, name: &str) -> Result<String> {
		let form = |path: &str, body: String| {
			let kind = "application/x-www-form-urlencoded";
			self.send(
				Request::post(format!("/v1/collector/{path}"))
					.header("content-type", kind)
					.body(body.into())
					.unwrap(),
			)
		};
		let started = form(
			"pair",
			format!(
				"client_id=eddington-collector&collector={name}&installation={}",
				Uuid::new_v4()
			),
		);
		let Answer(_, started) = started.await?;
		let answer = json!({"code": started["user_code"], "approve": true});
		let approved = self.user("POST", "/v1/account/pairing/answer", &answer);
		ensure!(approved.await?.0 == 204, "not approved");
		let device = started["device_code"].as_str().context("a code")?;
		let grant = "urn:ietf:params:oauth:grant-type:device_code";
		let paired = form(
			"token",
			format!("client_id=eddington-collector&grant_type={grant}&device_code={device}"),
		);
		let Answer(_, paired) = paired.await?;
		Ok(paired["access_token"].as_str().context("a token")?.into())
	}

	async fn report(&self, token: &str, id: &str, stream: &str) -> Result<Answer> {
		let found = json!({"frontier_id": id, "name": "Jameson", "stream_id": stream});
		self.post("/v1/collector/commanders", token, &found).await
	}

	/// Accepts the only commander that waits.
	pub(super) async fn accept(&self) -> Result<()> {
		let path = "/v1/account/collectors";
		let Answer(_, list) = self.user("GET", path, &Value::Null).await?;
		for collector in list["collectors"].as_array().context("a list")? {
			for commander in collector["commanders"].as_array().context("a list")? {
				if commander["is_accepted"].is_null() && commander["commander"].is_null() {
					let id = collector["id"].as_str().context("an ID")?;
					let body = json!({"frontier_id": commander["frontier_id"], "accept": true});
					let path = format!("{path}/{id}/commanders");
					let answer = self.user("POST", &path, &body).await?;
					ensure!(answer.0 == 204, "not accepted: {}", answer.1);
					return Ok(());
				}
			}
		}
		anyhow::bail!("nobody waits")
	}

	/// Revokes the first collector that can still upload.
	pub(super) async fn revoke(&self) -> Result<()> {
		let path = "/v1/account/collectors";
		let Answer(_, list) = self.user("GET", path, &Value::Null).await?;
		let list = list["collectors"].as_array().context("a list")?;
		let first = list
			.iter()
			.find(|collector| collector["is_revoked"] == false);
		let id = first.context("a collector")?["id"]
			.as_str()
			.context("an ID")?;
		let path = format!("{path}/{id}");
		let answer = self.user("DELETE", &path, &Value::Null);
		ensure!(answer.await?.0 == 204, "not revoked");
		Ok(())
	}

	/// Uploads a visit to a system as one record.
	async fn visit(
		&self,
		token: &str,
		to: &str,
		(collector, stream): (&str, &str),
		(sequence, system): (u64, &str),
	) -> Result<Answer> {
		let line = json!({"timestamp": "2026-05-10T00:00:00Z", "event": "Location",
			"StarSystem": system, "SystemAddress": sequence, "StarPos": [1, 2, 3]});
		let mut upload = batch(vec![rec(sequence, &line.to_string())]);
		(upload.collector_id, upload.stream_id) = (collector.into(), stream.into());
		let path = format!("/v1/collector/events{to}");
		self.post(&path, token, &serde_json::to_value(upload)?)
			.await
	}

	pub(super) async fn system(&self, commander: &str) -> Result<String> {
		let path = format!("/v1/commander/context?commander={commander}");
		let Answer(status, context) = self.read(&path, READER).await?;
		ensure!(status == 200, "{commander}: {context}");
		let text = context.to_string();
		let found = ["Alpha", "Beta", "Gamma"]
			.into_iter()
			.find(|name| text.contains(name));
		Ok(found.unwrap_or("nowhere").to_owned())
	}
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn a_paired_collector_goes_on_with_its_journal_and_adds_a_commander() -> Result<()> {
	let mut setup = Setup::new().await?;
	let root = ("game-pc", "root");
	let first = setup.visit(TOKEN_FILE, "", root, (1, "Alpha")).await?;
	assert_eq!(first.0, 200);

	// The journal is known, so nobody has to confirm its commander.
	let game = setup.pair("game-pc").await?;
	let known = setup.report(&game, "F1", "root").await?;
	assert_eq!(known.commander()?, "local", "{}", known.1);
	let to = "?commander=local";
	let next = setup.visit(&game, to, root, (2, "Alpha")).await?;
	assert_eq!(
		(next.0, &next.1["received_through"]),
		(StatusCode::OK, &json!(2))
	);
	let again = setup.visit(&game, to, root, (2, "Alpha")).await?;
	assert_eq!(again.1["duplicates"].as_array().map(Vec::len), Some(1));
	// The token file still works.
	let old = setup.visit(TOKEN_FILE, "", root, (3, "Alpha")).await?;
	assert_eq!(old.0, 200);

	// The second commander of the same journal folder.
	let second = ("game-pc", "second");
	assert_eq!(
		setup.report(&game, "F2", "second").await?.status(),
		"waiting"
	);
	let early = setup.visit(&game, "", second, (1, "Beta")).await?;
	assert!(early.is(400, "commander_required"), "{}", early.1);
	setup.accept().await?;
	let other = setup.report(&game, "F2", "second").await?.commander()?;
	assert!(other.starts_with("jameson-"), "{other}");
	let to = format!("?commander={other}");
	assert_eq!(setup.visit(&game, &to, second, (1, "Beta")).await?.0, 200);
	assert_eq!(setup.system("local").await?, "Alpha");
	assert_eq!(setup.system(&other).await?, "Beta");
	// A stream can't go to the wrong commander.
	let mixed = setup.visit(&game, &to, root, (4, "Alpha")).await?;
	assert!(mixed.is(409, "stream_conflict"), "{}", mixed.1);

	// It uploads, and nothing else.
	let context = format!("/v1/commander/context{to}");
	assert_eq!(setup.read(&context, &game).await?.0, 401);
	let elsewhere = setup.visit(&game, "?commander=another", root, (4, "Alpha"));
	assert!(elsewhere.await?.is(403, "commander_not_linked"));

	setup.start().await?;
	assert_eq!(setup.system("local").await?, "Alpha");
	assert_eq!(setup.system(&other).await?, "Beta");
	let next = setup.visit(&game, &to, second, (2, "Beta")).await?;
	assert_eq!(
		(next.0, &next.1["received_through"]),
		(StatusCode::OK, &json!(2))
	);
	let list = setup.user("GET", "/v1/dashboard/commanders", &Value::Null);
	let Answer(_, list) = list.await?;
	assert_eq!(list["commanders"][0]["name"], "Main");
	assert_eq!(list["commanders"][1]["name"], "Jameson");
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn collectors_never_share_a_commander() -> Result<()> {
	let setup = Setup::new().await?;
	// The settings describe this collector, whose journal is still empty.
	let game = setup.pair("game-pc").await?;
	assert_eq!(setup.report(&game, "F1", "root").await?.status(), "waiting");
	setup.accept().await?;
	assert_eq!(
		setup.report(&game, "F1", "root").await?.commander()?,
		"local"
	);
	let to = "?commander=local";
	let root = ("game-pc", "root");
	assert_eq!(setup.visit(&game, to, root, (1, "Alpha")).await?.0, 200);

	// The same Frontier ID, even with the same name, is another commander.
	let deck = setup.pair("deck").await?;
	assert_eq!(setup.report(&deck, "F1", "root").await?.status(), "waiting");
	setup.accept().await?;
	let other = setup.report(&deck, "F1", "root").await?.commander()?;
	assert_ne!(other, "local");
	let own = format!("?commander={other}");
	let there = ("deck", "root");
	assert_eq!(setup.visit(&deck, &own, there, (1, "Gamma")).await?.0, 200);
	let refused = setup.visit(&deck, to, there, (2, "Gamma")).await?;
	assert!(refused.is(403, "commander_not_linked"), "{}", refused.1);
	assert_eq!(setup.system("local").await?, "Alpha");
	assert_eq!(setup.system(&other).await?, "Gamma");
	// Nor can one with the name and the stream of the first take its commander.
	let copy = setup.pair("game-pc").await?;
	let refused = setup.report(&copy, "F1", "root").await?;
	assert!(refused.is(403, "commander_taken"), "{}", refused.1);

	// Revoking one stops only that one, at its next upload.
	let path = "/v1/account/collectors";
	let Answer(_, list) = setup.user("GET", path, &Value::Null).await?;
	let list = list["collectors"].as_array().context("a list")?;
	let first = list
		.iter()
		.find(|collector| collector["commanders"][0]["commander"] == "local")
		.context("the first collector")?;
	let path = format!("{path}/{}", first["id"].as_str().context("an ID")?);
	assert_eq!(setup.user("DELETE", &path, &Value::Null).await?.0, 204);
	let refused = setup.visit(&game, to, root, (2, "Alpha")).await?;
	assert!(refused.is(401, "collector_refused"), "{}", refused.1);
	assert_eq!(setup.visit(&deck, &own, there, (2, "Gamma")).await?.0, 200);
	assert_eq!(setup.system("local").await?, "Alpha");
	drop(setup.database);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn a_commander_that_could_not_be_opened_is_opened_later() -> Result<()> {
	let mut setup = Setup::new().await?;
	let deck = setup.pair("deck").await?;
	let own = ("deck", "own");
	assert_eq!(setup.report(&deck, "F1", "own").await?.status(), "waiting");
	setup.accept().await?;
	let root = setup.directory.0.join("commanders");
	std::fs::write(&root, "not a directory")?;
	let refused = setup.report(&deck, "F1", "own").await?;
	assert!(refused.is(503, "commander_unavailable"), "{}", refused.1);
	std::fs::remove_file(&root)?;
	let id = setup.report(&deck, "F1", "own").await?.commander()?;
	let to = format!("?commander={id}");
	assert_eq!(setup.visit(&deck, &to, own, (1, "Beta")).await?.0, 200);

	// The API starts without it, and the collector's next upload brings it back.
	let hidden = setup.directory.0.join("hidden");
	std::fs::rename(&root, &hidden)?;
	std::fs::write(&root, "not a directory")?;
	setup.start().await?;
	let refused = setup.visit(&deck, &to, own, (2, "Beta")).await?;
	assert!(refused.is(503, "commander_unavailable"), "{}", refused.1);
	std::fs::remove_file(&root)?;
	std::fs::rename(&hidden, &root)?;
	let next = setup.visit(&deck, &to, own, (2, "Beta")).await?;
	assert_eq!(next.1["received_through"], 2, "{}", next.1);
	assert_eq!(setup.system(&id).await?, "Beta");
	Ok(())
}

#[test]
fn an_id_shows_the_name() {
	let id = |name| new_id(name).as_str().rsplit_once('-').unwrap().0.to_owned();
	assert_eq!(id("Test  Pilot 7"), "test-pilot-7");
	assert_eq!(id("Æ"), "commander");
	assert_eq!(id(&"a".repeat(64)).len(), 40);
	assert_ne!(new_id("a").as_str(), new_id("a").as_str());
}
