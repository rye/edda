//! Whole requests against a disposable database, with a passkey made in software.
use crate::{
	Accounts, Config,
	database::{Database, PersonChange, install, operator},
	secret::Token,
};
use anyhow::{Context, Result, ensure};
use axum::{
	Router,
	body::{Body, to_bytes},
	http::{Method, Request, StatusCode, header},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as BASE64};
use edd_test_support::{MailServer, TestDatabase};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tower::ServiceExt;
use uuid::Uuid;

const DOMAIN: &str = "example.com";
pub(crate) const ORIGIN: &str = "https://app.example.com";

const PRESENT: u8 = 1;
const VERIFIED: u8 = 4;
const HAS_CREDENTIAL: u8 = 0x40;

/// A passkey, and what an attacker could change about its answers.
pub(crate) struct Authenticator {
	key: SigningKey,
	id: [u8; 16],
	user: Vec<u8>,
	pub(crate) origin: &'static str,
	pub(crate) domain: &'static str,
	flags: u8,
	counter: u32,
}

impl Authenticator {
	pub(crate) fn new() -> Self {
		let mut secret = [7; 32];
		getrandom::fill(&mut secret[1..]).unwrap();
		Self {
			key: SigningKey::from_slice(&secret).unwrap(),
			id: *Uuid::new_v4().as_bytes(),
			user: Vec::new(),
			origin: ORIGIN,
			domain: DOMAIN,
			flags: PRESENT | VERIFIED,
			counter: 0,
		}
	}

	fn client_data(&self, kind: &str, options: &Value) -> Vec<u8> {
		json!({
			"type": kind, "challenge": options["challenge"], "origin": self.origin,
			"crossOrigin": false,
		})
		.to_string()
		.into_bytes()
	}

	fn authenticator_data(&self, flags: u8) -> Vec<u8> {
		let mut data = Sha256::digest(self.domain).to_vec();
		data.push(self.flags | flags);
		data.extend(self.counter.to_be_bytes());
		data
	}

	fn register(&mut self, options: &Value) -> Value {
		self.user = BASE64
			.decode(options["user"]["id"].as_str().unwrap())
			.unwrap();
		let point = self.key.verifying_key().to_sec1_point(false);
		let mut data = self.authenticator_data(HAS_CREDENTIAL);
		data.extend([0; 16]);
		data.extend(u16::try_from(self.id.len()).unwrap().to_be_bytes());
		data.extend(self.id);
		// {1: 2, 3: -7, -1: 1, -2: x, -3: y}
		data.extend([0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 32]);
		data.extend(point.x().unwrap());
		data.extend([0x22, 0x58, 32]);
		data.extend(point.y().unwrap());
		// {"fmt": "none", "attStmt": {}, "authData": data}
		let mut object = vec![0xa3, 0x63];
		object.extend(b"fmt\x64none\x67attStmt\xa0\x68authData\x58");
		object.push(u8::try_from(data.len()).unwrap());
		object.extend(data);
		json!({
			"id": BASE64.encode(self.id), "rawId": BASE64.encode(self.id), "type": "public-key",
			"response": {
				"attestationObject": BASE64.encode(object),
				"clientDataJSON": BASE64.encode(self.client_data("webauthn.create", options)),
				"transports": ["internal"],
			},
			"clientExtensionResults": {},
		})
	}

	fn answer(&self, options: &Value) -> Value {
		let client_data = self.client_data("webauthn.get", options);
		let data = self.authenticator_data(0);
		let signed = [data.as_slice(), &Sha256::digest(&client_data)].concat();
		let signature: Signature = self.key.sign(&signed);
		json!({
			"id": BASE64.encode(self.id), "rawId": BASE64.encode(self.id), "type": "public-key",
			"response": {
				"authenticatorData": BASE64.encode(data),
				"clientDataJSON": BASE64.encode(client_data),
				"signature": BASE64.encode(signature.to_der()),
				"userHandle": BASE64.encode(&self.user),
			},
			"clientExtensionResults": {},
		})
	}
}

pub(crate) struct Fixture {
	database: TestDatabase,
	config: Config,
	pub(crate) accounts: Accounts,
	pub(crate) mail: MailServer,
}

/// The schema is updated before the new program starts, and the old one may have to
/// start again meanwhile.
#[tokio::test]
#[ignore = "disposable PostgreSQL required"]
async fn an_older_program_accepts_newer_migrations_that_do_not_break_it() -> Result<()> {
	let fixture = Fixture::new().await?;
	let mut db = fixture.database.connect().await?;
	let digest = "0".repeat(64);
	let newer = "INSERT INTO edd_account.migration(version, sha256, is_breaking) \
		VALUES ($1, $2, $3)";
	sqlx::query(newer)
		.bind(9998)
		.bind(&digest)
		.bind(false)
		.execute(&mut db)
		.await?;
	Accounts::open(&fixture.config).await?;
	// The older program doesn't know what the newer one granted.
	install(&mut db, &fixture.config.user).await.unwrap_err();

	sqlx::query(newer)
		.bind(9999)
		.bind(&digest)
		.bind(true)
		.execute(&mut db)
		.await?;
	let refused = Accounts::open(&fixture.config).await.err();
	refused.context("a breaking migration was accepted")?;

	// A schema that lacks something is refused as before.
	sqlx::raw_sql("DELETE FROM edd_account.migration WHERE version > 91")
		.execute(&mut db)
		.await?;
	let refused = Accounts::open(&fixture.config).await.err();
	refused.context("a missing migration was accepted")?;
	Ok(())
}

/// One browser with its cookie.
pub(crate) struct Browser {
	routes: Router,
	origin: String,
	cookie: Option<String>,
}

pub(crate) struct Answer {
	pub(crate) status: StatusCode,
	pub(crate) body: Value,
}

impl Answer {
	pub(crate) fn is(&self, status: StatusCode, code: &str) -> bool {
		self.status == status && self.body["error"] == code
	}
}

impl Fixture {
	pub(crate) async fn new() -> Result<Self> {
		let mail = MailServer::start().await?;
		let mut database = TestDatabase::create().await?;
		let login = format!("{}_api", database.name());
		database.register_role_cleanup(vec![login.clone()])?;
		let mut db = database.connect().await?;
		// It may also be the login that searches the galaxy.
		sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
			"CREATE ROLE {login} LOGIN; ALTER ROLE {login} \
			SET default_transaction_read_only = on"
		)))
		.execute(&mut db)
		.await?;
		install(&mut db, &login).await?;
		install(&mut db, &login).await.context("installing again")?;
		let config = Config {
			database: database.name().to_owned(),
			user: login,
			host: None,
			port: None,
			domain: DOMAIN.into(),
			origin: ORIGIN.into(),
			earlier: Vec::new(),
			mail: Some(toml::from_str(&format!(
				"server = '127.0.0.1'\nport = {}\nsecurity = 'none'\n\
				from = 'Eddington <no-reply@example.com>'",
				mail.port()
			))?),
			commanders_dir: None,
		};
		Ok(Self {
			accounts: Accounts::open(&config).await?,
			config,
			database,
			mail,
		})
	}

	/// Changes the database behind the API's back.
	pub(crate) async fn sql(&self, sql: &str) -> Result<()> {
		let mut db = self.database.connect().await?;
		sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
			.execute(&mut db)
			.await?;
		Ok(())
	}

	pub(crate) async fn column<T>(&self, sql: &str) -> Result<Vec<T>>
	where
		T: Send + Unpin + for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres>,
	{
		let mut db = self.database.connect().await?;
		Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
			.fetch_all(&mut db)
			.await?)
	}

	pub(crate) async fn link(&self, email: &str) -> Result<String> {
		let mut db = self.database.connect().await?;
		let account = if let Some(account) = operator::find(&mut db, email).await? {
			account.id
		} else {
			operator::add(&mut db, email, "Test pilot", false)
				.await?
				.context("a new account")?
		};
		let token = Token::new()?;
		operator::create_link(&mut db, account, token.hash()).await?;
		Ok(token.expose().to_owned())
	}

	/// Restarts the API with other settings.
	pub(crate) async fn restart(&mut self, change: impl FnOnce(&mut Config)) -> Result<()> {
		change(&mut self.config);
		self.accounts = Accounts::open(&self.config).await?;
		Ok(())
	}

	pub(crate) fn browser(&self) -> Browser {
		Browser {
			routes: self.accounts.routes(),
			origin: self.config.origin.clone(),
			cookie: None,
		}
	}

	pub(crate) async fn enrolled(&self, email: &str) -> Result<(Browser, Authenticator)> {
		let mut browser = self.browser();
		let mut passkey = Authenticator::new();
		let link = self.link(email).await?;
		let answer = browser.enroll(&link, &mut passkey).await?;
		ensure!(answer.status == StatusCode::NO_CONTENT, "enrollment failed");
		Ok((browser, passkey))
	}
}

impl Browser {
	/// The same browser after the API has restarted.
	pub(crate) fn reload(&mut self, fixture: &Fixture) {
		self.routes = fixture.accounts.routes();
	}

	/// Sends no `Origin`, as for a plain page load.
	pub(crate) fn forget_origin(&mut self) {
		self.origin.clear();
	}

	pub(crate) fn is_signed_in(&self) -> bool {
		self.cookie.is_some()
	}

	pub(crate) async fn send(
		&mut self,
		method: Method,
		path: &str,
		body: Option<Value>,
	) -> Result<Answer> {
		self.exchange("app.example.com", method, path, body).await
	}

	/// Posts with another `Host` than the real one.
	pub(crate) async fn post_to(&mut self, host: &str, path: &str, body: Value) -> Result<Answer> {
		self.exchange(host, Method::POST, path, Some(body)).await
	}

	async fn exchange(
		&mut self,
		host: &str,
		method: Method,
		path: &str,
		body: Option<Value>,
	) -> Result<Answer> {
		let mut request = Request::builder()
			.method(method)
			.uri(format!("/v1/account{path}"))
			.header(header::HOST, host)
			.header(header::USER_AGENT, "Test browser")
			.header(header::CONTENT_TYPE, "application/json");
		if !self.origin.is_empty() {
			request = request.header(header::ORIGIN, &self.origin);
		}
		if let Some(cookie) = &self.cookie {
			request = request.header(header::COOKIE, cookie);
		}
		let body = body.map_or_else(Body::empty, |body| Body::from(body.to_string()));
		let response = self.routes.clone().oneshot(request.body(body)?).await?;
		ensure!(response.headers()[header::CACHE_CONTROL] == "no-store");
		if let Some(set) = response.headers().get(header::SET_COOKIE) {
			let (pair, _) = set.to_str()?.split_once(';').context("cookie attributes")?;
			self.cookie = (!pair.ends_with('=')).then(|| pair.to_owned());
		}
		let status = response.status();
		let bytes = to_bytes(response.into_body(), 1 << 20).await?;
		let body = if bytes.is_empty() {
			Value::Null
		} else {
			serde_json::from_slice(&bytes)?
		};
		Ok(Answer { status, body })
	}

	pub(crate) async fn post(&mut self, path: &str, body: Value) -> Result<Answer> {
		self.send(Method::POST, path, Some(body)).await
	}

	async fn start(&mut self, path: &str, body: Value) -> Result<(Value, Value)> {
		let answer = self.post(path, body).await?;
		ensure!(answer.status == StatusCode::OK, "{path}: {}", answer.body);
		Ok((
			answer.body["ceremony"].clone(),
			answer.body["options"].clone(),
		))
	}

	pub(crate) async fn enroll(
		&mut self,
		link: &str,
		passkey: &mut Authenticator,
	) -> Result<Answer> {
		let (ceremony, options) = self
			.start("/enroll/start", json!({"link": link, "name": "Laptop"}))
			.await?;
		let credential = passkey.register(&options);
		self.finish("/enroll/finish", &ceremony, credential).await
	}

	async fn finish(&mut self, path: &str, ceremony: &Value, credential: Value) -> Result<Answer> {
		self.post(
			path,
			json!({"ceremony": ceremony, "credential": credential}),
		)
		.await
	}

	pub(crate) async fn sign_in(&mut self, passkey: &Authenticator) -> Result<Answer> {
		let (ceremony, options) = self.start("/sign-in/start", json!({})).await?;
		self.finish("/sign-in/finish", &ceremony, passkey.answer(&options))
			.await
	}

	pub(crate) async fn verify(&mut self, passkey: &Authenticator) -> Result<Answer> {
		let (ceremony, options) = self.start("/verify/start", json!({})).await?;
		self.finish("/verify/finish", &ceremony, passkey.answer(&options))
			.await
	}

	pub(crate) async fn add_passkey(&mut self, passkey: &mut Authenticator) -> Result<Answer> {
		let (ceremony, options) = self
			.start("/passkeys/start", json!({"name": "Phone"}))
			.await?;
		let credential = passkey.register(&options);
		self.finish("/passkeys/finish", &ceremony, credential).await
	}

	pub(crate) async fn overview(&mut self) -> Result<Answer> {
		self.send(Method::GET, "", None).await
	}
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn a_link_enrolls_once_and_either_passkey_signs_in() -> Result<()> {
	let fixture = Fixture::new().await?;
	let link = fixture.link("one@example.com").await?;
	let (mut browser, mut laptop) = (fixture.browser(), Authenticator::new());
	assert_eq!(browser.overview().await?.status, StatusCode::UNAUTHORIZED);
	let enrolled = browser.enroll(&link, &mut laptop).await?;
	assert_eq!(enrolled.status, StatusCode::NO_CONTENT);
	let again = browser
		.post("/enroll/start", json!({"link": link, "name": "Other"}))
		.await?;
	assert!(again.is(StatusCode::GONE, "link_invalid"));

	let overview = browser.overview().await?.body;
	assert_eq!(overview["account"]["email"], "one@example.com");
	assert_eq!(overview["passkeys"][0]["domain"], DOMAIN);
	assert_eq!(overview["sessions"][0]["device"], "Test browser");

	let mut phone = Authenticator::new();
	assert_eq!(
		browser.add_passkey(&mut phone).await?.status,
		StatusCode::CREATED
	);
	assert!(
		browser
			.add_passkey(&mut phone)
			.await?
			.is(StatusCode::FORBIDDEN, "passkey_refused")
	);
	let (mut stranger, _) = fixture.enrolled("two@example.com").await?;
	let owner = phone.user.clone();
	assert!(
		stranger
			.add_passkey(&mut phone)
			.await?
			.is(StatusCode::CONFLICT, "already_registered")
	);
	phone.user = owner;
	assert_eq!(
		browser.post("/sign-out", json!({})).await?.status,
		StatusCode::NO_CONTENT
	);
	assert!(browser.cookie.is_none());
	for passkey in [&laptop, &phone] {
		assert_eq!(
			browser.sign_in(passkey).await?.status,
			StatusCode::NO_CONTENT
		);
		assert_eq!(browser.overview().await?.status, StatusCode::OK);
	}
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn forged_or_repeated_answers_are_refused() -> Result<()> {
	let fixture = Fixture::new().await?;
	let (_, mut passkey) = fixture.enrolled("one@example.com").await?;
	let mut browser = fixture.browser();
	let refused = |answer: Answer| answer.is(StatusCode::FORBIDDEN, "passkey_refused");

	for change in [
		|key: &mut Authenticator| key.origin = "https://app.example.com.evil.test",
		|key: &mut Authenticator| key.origin = "https://other.example.com",
		|key: &mut Authenticator| key.domain = "evil.test",
		|key: &mut Authenticator| key.flags = PRESENT,
		|key: &mut Authenticator| key.key = Authenticator::new().key,
		|key: &mut Authenticator| key.id[0] ^= 1,
		|key: &mut Authenticator| key.user[0] ^= 1,
	] {
		let mut forged = Authenticator {
			key: passkey.key.clone(),
			user: passkey.user.clone(),
			..passkey
		};
		change(&mut forged);
		assert!(refused(browser.sign_in(&forged).await?));
		assert!(browser.cookie.is_none());
	}

	// A ceremony takes one answer, and an answer fits only its own ceremony.
	let (ceremony, options) = browser.start("/sign-in/start", json!({})).await?;
	let answer = passkey.answer(&options);
	let (other, _) = browser.start("/sign-in/start", json!({})).await?;
	assert!(refused(
		browser
			.finish("/sign-in/finish", &other, answer.clone())
			.await?
	));
	let first = browser
		.finish("/sign-in/finish", &ceremony, answer.clone())
		.await?;
	assert_eq!(first.status, StatusCode::NO_CONTENT);
	assert!(refused(
		browser.finish("/sign-in/finish", &ceremony, answer).await?
	));

	// Once an authenticator counts its signatures, the count can't go back.
	passkey.counter = 5;
	assert_eq!(
		browser.sign_in(&passkey).await?.status,
		StatusCode::NO_CONTENT
	);
	assert!(refused(browser.sign_in(&passkey).await?));
	passkey.counter = 6;
	assert_eq!(
		browser.sign_in(&passkey).await?.status,
		StatusCode::NO_CONTENT
	);

	// A registration has to be verified too, and leaves the link usable if it isn't.
	let link = fixture.link("two@example.com").await?;
	let mut unverified = Authenticator::new();
	unverified.flags = PRESENT;
	assert!(refused(
		fixture.browser().enroll(&link, &mut unverified).await?
	));
	let enrolled = fixture
		.browser()
		.enroll(&link, &mut Authenticator::new())
		.await?;
	assert_eq!(enrolled.status, StatusCode::NO_CONTENT);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn sensitive_changes_need_a_recent_check_and_leave_one_passkey() -> Result<()> {
	let fixture = Fixture::new().await?;
	let (mut browser, laptop) = fixture.enrolled("one@example.com").await?;
	let only = browser.overview().await?.body["passkeys"][0]["id"].clone();
	let remove = |id: &Value| format!("/passkeys/{}", id.as_str().unwrap());
	assert!(
		browser
			.send(Method::DELETE, &remove(&only), None)
			.await?
			.is(StatusCode::CONFLICT, "last_passkey")
	);

	let mut db = fixture.database.connect().await?;
	let age = "UPDATE edd_account.session SET verified_at = now() - interval '6 minutes'";
	sqlx::raw_sql(age).execute(&mut db).await?;
	for (method, path, body) in [
		(
			Method::POST,
			"/passkeys/start".to_owned(),
			Some(json!({"name": "Phone"})),
		),
		(Method::DELETE, remove(&only), None),
	] {
		assert!(
			browser
				.send(method, &path, body)
				.await?
				.is(StatusCode::FORBIDDEN, "verify_again")
		);
	}
	// Someone else's passkey doesn't count.
	let (_, stranger) = fixture.enrolled("two@example.com").await?;
	assert!(
		browser
			.verify(&stranger)
			.await?
			.is(StatusCode::FORBIDDEN, "passkey_refused")
	);
	assert_eq!(
		browser.verify(&laptop).await?.status,
		StatusCode::NO_CONTENT
	);
	let mut phone = Authenticator::new();
	let added = browser.add_passkey(&mut phone).await?;
	assert_eq!(added.status, StatusCode::CREATED);

	// Removing a passkey also ends the sessions that it started.
	let mut other = fixture.browser();
	assert_eq!(other.sign_in(&phone).await?.status, StatusCode::NO_CONTENT);
	let phone_id = remove(&added.body["id"]);
	let (mut stranger, _) = fixture.enrolled("three@example.com").await?;
	assert!(
		stranger
			.send(Method::DELETE, &phone_id, None)
			.await?
			.is(StatusCode::NOT_FOUND, "not_found")
	);
	let removed = browser.send(Method::DELETE, &phone_id, None).await?;
	assert_eq!(removed.status, StatusCode::NO_CONTENT);
	assert_eq!(other.overview().await?.status, StatusCode::UNAUTHORIZED);
	assert!(
		other
			.sign_in(&phone)
			.await?
			.is(StatusCode::FORBIDDEN, "passkey_refused")
	);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn ended_sessions_are_refused_and_close_their_streams() -> Result<()> {
	let fixture = Fixture::new().await?;
	let (mut laptop, passkey) = fixture.enrolled("one@example.com").await?;
	let mut phone = fixture.browser();
	phone.sign_in(&passkey).await?;
	let guard = |browser: &Browser| {
		let mut headers = axum::http::HeaderMap::new();
		headers.insert(
			header::COOKIE,
			browser.cookie.as_ref().unwrap().parse().unwrap(),
		);
		let accounts = fixture.accounts.clone();
		async move {
			let session = accounts.session(&Method::GET, &headers).await.unwrap();
			session.guard()
		}
	};
	let (own, other) = (guard(&laptop).await, guard(&phone).await);
	let id = phone.overview().await?.body["session"].clone();
	let (mut stranger, _) = fixture.enrolled("two@example.com").await?;
	let path = format!("/sessions/{}", id.as_str().unwrap());
	let foreign = stranger.send(Method::DELETE, &path, None).await?;
	assert!(foreign.is(StatusCode::NOT_FOUND, "not_found"));
	assert!(other.is_valid());
	let ended = laptop.send(Method::DELETE, &path, None).await?;
	assert_eq!(ended.status, StatusCode::NO_CONTENT);
	assert_eq!(phone.overview().await?.status, StatusCode::UNAUTHORIZED);
	tokio::time::timeout(Duration::from_secs(1), other.ended()).await?;
	assert!(own.is_valid());

	// Another process has no access to the open streams, so the database is checked.
	let (stop, shutdown) = tokio::sync::watch::channel(false);
	let watch = tokio::spawn(fixture.accounts.clone().watch(shutdown));
	let mut db = fixture.database.connect().await?;
	let account = operator::find(&mut db, "ONE@example.com").await?.unwrap();
	operator::change(&mut db, account.id, PersonChange::Disable).await?;
	assert_eq!(laptop.overview().await?.status, StatusCode::UNAUTHORIZED);
	tokio::time::timeout(Duration::from_secs(15), own.ended()).await?;
	stop.send_replace(true);
	watch.await?;
	assert!(
		laptop
			.sign_in(&passkey)
			.await?
			.is(StatusCode::FORBIDDEN, "passkey_refused")
	);
	operator::change(&mut db, account.id, PersonChange::Enable).await?;
	assert_eq!(
		laptop.sign_in(&passkey).await?.status,
		StatusCode::NO_CONTENT
	);
	let session = serde_json::from_value(laptop.overview().await?.body["session"].clone())?;
	let api = Database::new(&fixture.config)?;
	let domains = [DOMAIN.to_owned()];
	let ended = api.ended_sessions(&[session], &domains).await.unwrap();
	assert_eq!(ended, Vec::<Uuid>::new());
	for age in [
		"UPDATE edd_account.session SET last_seen_at = now() - interval '15 days'",
		"UPDATE edd_account.session SET last_seen_at = now(), expires_at = now()",
	] {
		sqlx::raw_sql(age).execute(&mut db).await?;
		assert_eq!(laptop.overview().await?.status, StatusCode::UNAUTHORIZED);
		let ended = api.ended_sessions(&[session], &domains).await.unwrap();
		assert_eq!(ended, [session]);
	}
	Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_unfinished_body_does_not_hold_its_connection() {
	let config = Config {
		database: "never_opened".into(),
		user: "nobody".into(),
		host: None,
		port: None,
		domain: DOMAIN.into(),
		origin: ORIGIN.into(),
		earlier: Vec::new(),
		mail: None,
		commanders_dir: None,
	};
	let request = Request::post("/v1/account/sign-in/finish")
		.header(header::ORIGIN, ORIGIN)
		.header(header::CONTENT_TYPE, "application/json")
		.body(Body::from_stream(futures_util::stream::pending::<
			Result<&[u8], std::io::Error>,
		>()))
		.unwrap();
	let response = Accounts::unchecked(&config)
		.unwrap()
		.routes()
		.oneshot(request)
		.await
		.unwrap();
	assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn the_database_keeps_no_tokens_and_the_api_cannot_change_the_schema() -> Result<()> {
	let fixture = Fixture::new().await?;
	let link = fixture.link("unused@example.com").await?;
	let (browser, _) = fixture.enrolled("one@example.com").await?;
	let cookie = browser.cookie.context("a session")?;
	let (_, session) = cookie.split_once('=').context("a token")?;
	let mut db = fixture.database.connect().await?;
	let rows: String = sqlx::query_scalar(
		"SELECT concat((SELECT string_agg(s::text, '') FROM edd_account.session s),
			(SELECT string_agg(l::text, '') FROM edd_account.link l))",
	)
	.fetch_one(&mut db)
	.await?;
	for token in [link.as_str(), session] {
		let raw = BASE64.decode(token)?;
		let hex = format!("{:x}", Uuid::from_slice(&raw[..16])?.simple());
		assert!(!rows.contains(token) && !rows.contains(&hex));
	}

	let login = &fixture.config.user;
	let mut api = <sqlx::PgConnection as sqlx::Connection>::connect_with(
		&fixture.database.options().username(login),
	)
	.await?;
	sqlx::raw_sql("SET default_transaction_read_only = off")
		.execute(&mut api)
		.await?;
	for denied in [
		"CREATE TABLE edd_account.extra()",
		"DROP TABLE edd_account.link",
		"DELETE FROM edd_account.migration",
		"DELETE FROM edd_account.account",
		"UPDATE edd_account.event SET actor_id = NULL",
		"DELETE FROM edd_account.event",
	] {
		sqlx::raw_sql(denied).execute(&mut api).await.unwrap_err();
	}
	// The login that owns the accounts could undo all of these.
	let owner: String = sqlx::query_scalar("SELECT current_user::text")
		.fetch_one(&mut db)
		.await?;
	install(&mut db, &owner).await.unwrap_err();
	let bystander = format!("{}_reader", fixture.database.name());
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {bystander}")))
		.execute(&mut db)
		.await?;
	let allowed: bool =
		sqlx::query_scalar("SELECT has_schema_privilege($1, 'edd_account', 'USAGE')")
			.bind(&bystander)
			.fetch_one(&mut db)
			.await?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("DROP ROLE {bystander}")))
		.execute(&mut db)
		.await?;
	assert!(!allowed);
	Ok(())
}
