//! Pairing collectors, against a disposable database.
use crate::{
	Collector, Decision, Failure, Report,
	device::INTERVAL,
	tests::{Authenticator, Browser, Fixture},
};
use anyhow::{Context, Result};
use axum::{
	body::{Body, to_bytes},
	http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header},
};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

const GRANT: &str = "urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code";

/// A collector that asks to be paired.
struct Device<'a> {
	fixture: &'a Fixture,
	secret: String,
	code: String,
}

impl Fixture {
	async fn form(&self, path: &str, body: String) -> Result<(StatusCode, Value)> {
		let request = Request::post(format!("/v1/collector/{path}"))
			.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
			.body(Body::from(body))?;
		let response = self.accounts.routes().oneshot(request).await?;
		assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
		let status = response.status();
		let body = to_bytes(response.into_body(), 1 << 16).await?;
		Ok((status, serde_json::from_slice(&body)?))
	}

	async fn device(&self, name: &str, installation: Uuid) -> Result<Device<'_>> {
		let form = format!(
			"client_id=eddington-collector&scope=upload&collector={name}&installation={installation}"
		);
		let (status, body) = self.form("pair", form).await?;
		assert_eq!(status, StatusCode::OK, "{body}");
		let text =
			|key: &str| Ok::<_, anyhow::Error>(body[key].as_str().context("text")?.to_owned());
		let code = text("user_code")?;
		assert_eq!(body["verification_uri"], "https://app.example.com/pair");
		// The code is in no address, so that nobody approves by following a link.
		assert_eq!(body["verification_uri_complete"], Value::Null);
		assert_eq!(body["interval"], INTERVAL.as_secs());
		Ok(Device {
			fixture: self,
			secret: text("device_code")?,
			code,
		})
	}

	/// A collector with a credential.
	async fn paired(&self, user: &mut Browser, name: &str, id: Uuid) -> Result<String> {
		let device = self.device(name, id).await?;
		assert_eq!(device.answer(user, true).await?, StatusCode::NO_CONTENT);
		let (status, body) = device.poll().await?;
		assert_eq!(status, StatusCode::OK, "{body}");
		assert_eq!(body["token_type"], "Bearer");
		Ok(body["access_token"].as_str().context("a token")?.to_owned())
	}

	async fn collector(&self, token: &str) -> Result<Collector, Failure> {
		let mut headers = HeaderMap::new();
		let value = HeaderValue::from_str(&format!("Bearer {token}")).unwrap();
		headers.insert(header::AUTHORIZATION, value);
		self.accounts.collector(&headers).await
	}

	async fn report(&self, token: &str, id: &str) -> Result<(Collector, Report, Decision)> {
		let collector = self.collector(token).await.unwrap();
		let report = Report::new(id.into(), "Jameson".into()).context("a report")?;
		let decision = self.accounts.report_commander(&collector, &report).await;
		Ok((collector, report, decision.unwrap()))
	}
}

impl Device<'_> {
	async fn poll(&self) -> Result<(StatusCode, Value)> {
		let form = format!(
			"client_id=eddington-collector&grant_type={GRANT}&device_code={}",
			self.secret
		);
		self.fixture.form("token", form).await
	}

	async fn refusal(&self) -> Result<String> {
		let (status, body) = self.poll().await?;
		assert_eq!(status, StatusCode::BAD_REQUEST);
		Ok(body["error"].as_str().context("an error")?.to_owned())
	}

	async fn answer(&self, user: &mut Browser, approve: bool) -> Result<StatusCode> {
		let body = json!({"code": self.code.to_lowercase(), "approve": approve});
		Ok(user.post("/pairing/answer", body).await?.status)
	}
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn an_approved_collector_gets_a_credential_once() -> Result<()> {
	let fixture = Fixture::new().await?;
	let (mut user, passkey) = fixture.enrolled("one@example.com").await?;
	let device = fixture.device("game-pc", Uuid::new_v4()).await?;
	assert_eq!(device.refusal().await?, "authorization_pending");
	assert_eq!(device.refusal().await?, "slow_down");

	let code = json!({"code": device.code});
	let shown = user.post("/pairing", code.clone()).await?;
	assert_eq!(shown.body, json!({"name": "game-pc", "is_known": false}));
	let mut stranger = fixture.browser();
	let answer = stranger.post("/pairing", code).await?;
	assert!(answer.is(StatusCode::UNAUTHORIZED, "signed_out"));

	// Approving needs a recent passkey check.
	fixture
		.sql("UPDATE edd_account.session SET verified_at = now() - interval '1 hour'")
		.await?;
	assert_eq!(device.answer(&mut user, true).await?, StatusCode::FORBIDDEN);
	user.verify(&passkey).await?;

	let quick = fixture.device("game-pc", Uuid::new_v4()).await?;
	assert_eq!(quick.answer(&mut user, true).await?, StatusCode::NO_CONTENT);
	// The database is away for a moment, which doesn't use up the approval.
	fixture
		.sql("ALTER TABLE edd_account.collector RENAME TO away")
		.await?;
	assert_eq!(quick.poll().await?.0, StatusCode::SERVICE_UNAVAILABLE);
	fixture
		.sql("ALTER TABLE edd_account.away RENAME TO collector")
		.await?;
	tokio::time::sleep(INTERVAL).await;
	let (status, body) = quick.poll().await?;
	assert_eq!(status, StatusCode::OK, "{body}");
	assert_eq!(quick.refusal().await?, "invalid_grant");
	let token = body["access_token"].as_str().context("a token")?.to_owned();
	assert_eq!(fixture.collector(&token).await.unwrap().name(), "game-pc");
	assert_eq!(
		fixture.collector("A").await.unwrap_err(),
		Failure::CollectorRefused
	);

	let denied = fixture.device("game-pc", Uuid::new_v4()).await?;
	denied.answer(&mut user, false).await?;
	assert_eq!(denied.refusal().await?, "access_denied");

	let hashes: Vec<Vec<u8>> = fixture
		.column("SELECT token_hash FROM edd_account.collector")
		.await?;
	assert_eq!(hashes.len(), 1);
	assert!(
		!hashes[0]
			.windows(8)
			.any(|part| token.as_bytes().windows(8).any(|other| part == other))
	);
	let mail = fixture.mail.next().await?;
	assert_eq!(mail.to, "one@example.com");
	assert!(mail.text.contains("game-pc"), "{}", mail.text);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn revoking_one_collector_leaves_the_other() -> Result<()> {
	let fixture = Fixture::new().await?;
	let (mut one, _) = fixture.enrolled("one@example.com").await?;
	let (mut two, _) = fixture.enrolled("two@example.com").await?;
	let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
	let game = fixture.paired(&mut one, "game-pc", first).await?;
	let deck = fixture.paired(&mut two, "deck", second).await?;

	let list = |answer: crate::tests::Answer| answer.body["collectors"].as_array().cloned();
	let own = list(one.send(Method::GET, "/collectors", None).await?).context("a list")?;
	assert_eq!(own.len(), 1);
	assert_eq!(own[0]["name"], "game-pc");
	assert_eq!(own[0]["approved_by"], "Test pilot");
	let path = format!("/collectors/{}", own[0]["id"].as_str().context("an ID")?);
	// Not by another user, who can't pair it again either.
	let answer = two.send(Method::DELETE, &path, None).await?;
	assert!(answer.is(StatusCode::NOT_FOUND, "not_found"));
	let device = fixture.device("game-pc", first).await?;
	assert_eq!(device.answer(&mut two, true).await?, StatusCode::FORBIDDEN);

	let revoked = one.send(Method::DELETE, &path, None).await?;
	assert_eq!(revoked.status, StatusCode::NO_CONTENT);
	assert_eq!(
		fixture.collector(&game).await.unwrap_err(),
		Failure::CollectorRefused
	);
	fixture.collector(&deck).await.unwrap();

	// A collector ends with the access of whoever approved it.
	fixture
		.sql(
			"UPDATE edd_account.account SET disabled_at = now() \
			WHERE email = 'two@example.com'",
		)
		.await?;
	assert_eq!(
		fixture.collector(&deck).await.unwrap_err(),
		Failure::CollectorRefused
	);
	// An administrator can take it over.
	fixture
		.sql("UPDATE edd_account.account SET is_admin = true WHERE email = 'one@example.com'")
		.await?;
	let deck = fixture.paired(&mut one, "deck", second).await?;
	fixture.collector(&deck).await.unwrap();
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn a_new_commander_waits_for_an_answer() -> Result<()> {
	let fixture = Fixture::new().await?;
	let (mut user, _): (Browser, Authenticator) = fixture.enrolled("one@example.com").await?;
	let installation = Uuid::new_v4();
	let token = fixture.paired(&mut user, "game-pc", installation).await?;
	let (collector, report, decision) = fixture.report(&token, "F123").await?;
	assert_eq!(decision, Decision::Waiting);

	let answer = user.send(Method::GET, "/collectors", None).await?;
	let row = &answer.body["collectors"][0];
	assert_eq!(row["commanders"][0]["name"], "Jameson");
	assert_eq!(row["commanders"][0]["is_accepted"], Value::Null);
	let path = format!(
		"/collectors/{}/commanders",
		row["id"].as_str().context("an ID")?
	);
	for (accept, expected) in [(false, Decision::Declined), (true, Decision::Accepted)] {
		let body = json!({"frontier_id": "F123", "accept": accept});
		assert_eq!(user.post(&path, body).await?.status, StatusCode::NO_CONTENT);
		assert_eq!(fixture.report(&token, "F123").await?.2, expected);
	}
	let accounts = &fixture.accounts;
	let linked = accounts.link_commander(&collector, &report, "jameson-1", true);
	assert_eq!(linked.await, Ok(true));
	assert!(
		fixture
			.collector(&token)
			.await
			.unwrap()
			.reports("jameson-1")
	);
	let late = json!({"frontier_id": "F123", "accept": false});
	assert_eq!(user.post(&path, late).await?.status, StatusCode::NOT_FOUND);

	// The same Frontier ID from another collector is another commander.
	let other = fixture.paired(&mut user, "deck", Uuid::new_v4()).await?;
	let (deck, report, decision) = fixture.report(&other, "F123").await?;
	assert_eq!(decision, Decision::Waiting);
	let linked = accounts.link_commander(&deck, &report, "jameson-1", false);
	assert_eq!(linked.await, Ok(false));
	assert!(
		!fixture
			.collector(&other)
			.await
			.unwrap()
			.reports("jameson-1")
	);

	// Pairing again keeps the commanders.
	let token = fixture.paired(&mut user, "game-pc", installation).await?;
	let decision = fixture.report(&token, "F123").await?.2;
	assert_eq!(decision, Decision::Linked("jameson-1".into()));
	let added = accounts.added_commanders().await.unwrap();
	assert_eq!(added.len(), 1);
	assert_eq!(added[0].commander, "jameson-1");

	// No PC has this many.
	for number in 1..64 {
		fixture.report(&token, &format!("G{number}")).await?;
	}
	let collector = fixture.collector(&token).await.unwrap();
	let more = Report::new("H1".into(), "Jameson".into()).context("a report")?;
	let refused = accounts.report_commander(&collector, &more).await;
	assert_eq!(refused, Err(Failure::TooManyCommanders));
	assert_eq!(fixture.report(&token, "G1").await?.2, Decision::Waiting);
	Ok(())
}
