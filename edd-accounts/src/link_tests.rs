//! Links by email, against a disposable database and a mail server on this machine.
use crate::{
	secret::Token,
	tests::{Authenticator, Browser, Fixture, ORIGIN},
};
use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use edd_test_support::Mail;
use serde_json::json;

const ENROLL: &str = "https://app.example.com/enroll#";
const CONFIRM: &str = "https://app.example.com/confirm#";

fn token(mail: &Mail, page: &str) -> Result<String> {
	let link = mail.word(page).with_context(|| mail.text.clone())?;
	Ok(link[page.len()..].to_owned())
}

struct Setup {
	fixture: Fixture,
	admin: Browser,
}

impl Setup {
	async fn new() -> Result<Self> {
		let fixture = Fixture::new().await?;
		let (admin, _) = fixture.enrolled("admin@example.com").await?;
		fixture
			.sql("UPDATE edd_account.account SET is_admin = true")
			.await?;
		Ok(Self { fixture, admin })
	}

	async fn invite(&mut self, email: &str) -> Result<StatusCode> {
		let body = json!({"email": email, "name": "Test pilot"});
		let answer = self.admin.post("/people", body).await?;
		// Whatever happened, the administrator never sees a link that is sent.
		assert!(!answer.body.to_string().contains('#'));
		Ok(answer.status)
	}

	/// The row that an administrator sees.
	async fn person(&mut self, email: &str) -> Result<Option<serde_json::Value>> {
		let answer = self.admin.send(Method::GET, "/people", None).await?;
		assert_eq!(answer.status, StatusCode::OK);
		let people = answer.body["people"].as_array().context("people")?;
		Ok(people
			.iter()
			.find(|person| person["email"] == email)
			.cloned())
	}

	async fn send_link(&mut self, email: &str) -> Result<StatusCode> {
		let person = self.person(email).await?.context("a person")?;
		let path = format!("/people/{}/link", person["id"].as_str().context("an ID")?);
		Ok(self.admin.send(Method::POST, &path, None).await?.status)
	}
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn an_invited_user_joins_and_later_recovers_the_account() -> Result<()> {
	let mut setup = Setup::new().await?;
	assert_eq!(setup.invite("new@example.com").await?, StatusCode::CREATED);
	let mail = setup.fixture.mail.next().await?;
	assert_eq!(mail.to, "new@example.com");
	let link = token(&mail, ENROLL)?;
	let person = setup.person("new@example.com").await?.context("a person")?;
	assert_eq!(person["is_verified"], false);
	assert_eq!(person["is_admin"], false);

	// Looking at the link, as its page does, leaves it usable.
	let mut user = setup.fixture.browser();
	for _ in 0..2 {
		let answer = user.post("/link", json!({"link": link})).await?;
		assert_eq!(answer.body["purpose"], "invite");
		assert_eq!(answer.body["sent_to"], "new@example.com");
	}
	let mut lost = Authenticator::new();
	let answer = user.enroll(&link, &mut lost).await?;
	assert_eq!(answer.status, StatusCode::NO_CONTENT);
	let person = setup.person("new@example.com").await?.context("a person")?;
	assert_eq!(person["is_verified"], true);
	let refused = user.post("/link", json!({"link": link})).await?;
	assert!(refused.is(StatusCode::GONE, "link_invalid"));
	let account = user.overview().await?.body["account"]["id"].clone();

	assert_eq!(
		setup.send_link("new@example.com").await?,
		StatusCode::CREATED
	);
	let replaced = token(&setup.fixture.mail.next().await?, ENROLL)?;
	assert_eq!(
		setup.send_link("new@example.com").await?,
		StatusCode::CREATED
	);
	let link = token(&setup.fixture.mail.next().await?, ENROLL)?;
	// Someone with the lost device asks for another address before that.
	let theirs = json!({"email": "thief@example.net"});
	let answer = user.post("/email", theirs).await?;
	assert_eq!(answer.status, StatusCode::ACCEPTED);
	let theft = token(&setup.fixture.mail.next().await?, CONFIRM)?;
	let mut other = setup.fixture.browser();
	let refused = other.post("/link", json!({"link": replaced})).await?;
	assert!(refused.is(StatusCode::GONE, "link_invalid"));
	let answer = other.post("/link", json!({"link": link})).await?;
	assert_eq!(answer.body["purpose"], "recover");
	let mut found = Authenticator::new();
	let answer = other.enroll(&link, &mut found).await?;
	assert_eq!(answer.status, StatusCode::NO_CONTENT);
	assert_eq!(user.overview().await?.status, StatusCode::UNAUTHORIZED);
	let refused = user.post("/email/confirm", json!({"link": theft})).await?;
	assert!(refused.is(StatusCode::GONE, "link_invalid"));
	let overview = other.overview().await?;
	assert_eq!(overview.body["account"]["id"], account);
	assert_eq!(overview.body["passkeys"].as_array().unwrap().len(), 2);
	let notice = setup.fixture.mail.next().await?;
	assert!(
		notice.text.contains("Someone used a link"),
		"{}",
		notice.text
	);

	// The old passkey can go at once.
	let old = overview.body["passkeys"][0]["id"]
		.as_str()
		.unwrap()
		.to_owned();
	let removed = other
		.send(Method::DELETE, &format!("/passkeys/{old}"), None)
		.await?;
	assert_eq!(removed.status, StatusCode::NO_CONTENT);
	let notice = setup.fixture.mail.next().await?;
	assert!(notice.text.contains("was removed"), "{}", notice.text);

	let history: Vec<String> = setup
		.fixture
		.column(
			"SELECT e.kind || ' ' || coalesce(actor.email, 'operator')
			FROM edd_account.event e LEFT JOIN edd_account.account actor ON actor.id = e.actor_id
			JOIN edd_account.account a ON a.id = e.account_id
			WHERE a.email = 'new@example.com' ORDER BY e.id",
		)
		.await?;
	assert_eq!(
		history,
		[
			"invite_sent admin@example.com",
			"enrolled new@example.com",
			"recovery_sent admin@example.com",
			"recovery_sent admin@example.com",
			"email_change_asked new@example.com",
			"recovered new@example.com",
			"passkey_removed new@example.com",
		]
	);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn a_link_works_only_in_time_and_for_its_purpose() -> Result<()> {
	let mut setup = Setup::new().await?;
	let (mut user, _) = setup.fixture.enrolled("user@example.com").await?;
	setup.send_link("user@example.com").await?;
	let recover = token(&setup.fixture.mail.next().await?, ENROLL)?;
	let body = json!({"email": "moved@example.com"});
	let answer = user.post("/email", body).await?;
	assert_eq!(answer.status, StatusCode::ACCEPTED);
	let mail = setup.fixture.mail.next().await?;
	assert_eq!(mail.to, "moved@example.com");
	let confirm = token(&mail, CONFIRM)?;

	let mut stranger = setup.fixture.browser();
	let wrong = json!({"link": confirm, "name": "Laptop"});
	let refused = stranger.post("/enroll/start", wrong).await?;
	assert!(refused.is(StatusCode::GONE, "link_invalid"));
	for link in [recover.as_str(), Token::new()?.expose(), "short"] {
		let refused = stranger
			.post("/email/confirm", json!({"link": link}))
			.await?;
		assert!(refused.is(StatusCode::GONE, "link_invalid"));
	}
	// Refusing them used neither up.
	for link in [&recover, &confirm] {
		let answer = stranger.post("/link", json!({"link": link})).await?;
		assert_eq!(answer.status, StatusCode::OK);
	}
	for (purpose, minutes) in [("recover", 15), ("change_email", 24 * 60)] {
		let lifetime: Vec<i32> = setup
			.fixture
			.column(&format!(
				"SELECT (extract(epoch FROM expires_at - created_at) / 60)::integer
				FROM edd_account.link WHERE purpose = '{purpose}'"
			))
			.await?;
		assert_eq!(lifetime, [minutes], "{purpose}");
	}

	// Confirming signs nobody in, and tells the old address.
	let answer = stranger
		.post("/email/confirm", json!({"link": confirm}))
		.await?;
	assert_eq!(answer.status, StatusCode::NO_CONTENT);
	assert_eq!(stranger.overview().await?.status, StatusCode::UNAUTHORIZED);
	let overview = user.overview().await?;
	assert_eq!(overview.body["account"]["email"], "moved@example.com");
	let notice = setup.fixture.mail.next().await?;
	assert_eq!(notice.to, "user@example.com");
	// The recovery link went to the old address.
	let refused = stranger.post("/link", json!({"link": recover})).await?;
	assert!(refused.is(StatusCode::GONE, "link_invalid"));

	setup.send_link("moved@example.com").await?;
	let late = token(&setup.fixture.mail.next().await?, ENROLL)?;
	setup
		.fixture
		.sql("UPDATE edd_account.link SET expires_at = now()")
		.await?;
	let body = json!({"link": late, "name": "Laptop"});
	let refused = stranger.post("/enroll/start", body).await?;
	assert!(refused.is(StatusCode::GONE, "link_invalid"));
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn using_one_link_ends_the_others() -> Result<()> {
	let mut setup = Setup::new().await?;
	setup.invite("new@example.com").await?;
	let invite = token(&setup.fixture.mail.next().await?, ENROLL)?;
	let printed = setup.fixture.link("new@example.com").await?;
	let mut user = setup.fixture.browser();
	let mut passkey = Authenticator::new();
	user.enroll(&printed, &mut passkey).await?;
	let refused = user.post("/link", json!({"link": invite})).await?;
	assert!(refused.is(StatusCode::GONE, "link_invalid"));

	// Removing a passkey ends what its holder may have asked for.
	user.add_passkey(&mut Authenticator::new()).await?;
	user.post("/email", json!({"email": "moved@example.com"}))
		.await?;
	let confirm = loop {
		let mail = setup.fixture.mail.next().await?;
		if mail.to == "moved@example.com" {
			break token(&mail, CONFIRM)?;
		}
	};
	let overview = user.overview().await?.body;
	let second = overview["passkeys"][1]["id"].as_str().context("an ID")?;
	let removed = user
		.send(Method::DELETE, &format!("/passkeys/{second}"), None)
		.await?;
	assert_eq!(removed.status, StatusCode::NO_CONTENT);
	let refused = user
		.post("/email/confirm", json!({"link": confirm}))
		.await?;
	assert!(refused.is(StatusCode::GONE, "link_invalid"));
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn administrators_change_everyone_but_themselves() -> Result<()> {
	let mut setup = Setup::new().await?;
	let (mut user, passkey) = setup.fixture.enrolled("user@example.com").await?;
	let path = |person: &serde_json::Value| format!("/people/{}", person["id"].as_str().unwrap());
	let theirs = path(&setup.person("user@example.com").await?.context("a user")?);
	let own = path(
		&setup
			.person("admin@example.com")
			.await?
			.context("an admin")?,
	);
	let change = |change: &str| json!({ "change": change });

	for wanted in ["make_admin", "disable", "sign_out"] {
		let refused = user.post(&theirs, change(wanted)).await?;
		assert!(refused.is(StatusCode::FORBIDDEN, "admin_required"));
		let refused = setup.admin.post(&own, change(wanted)).await?;
		assert!(refused.is(StatusCode::CONFLICT, "own_account"));
	}
	let unknown = format!("/people/{}", uuid::Uuid::nil());
	let refused = setup.admin.post(&unknown, change("disable")).await?;
	assert!(refused.is(StatusCode::NOT_FOUND, "not_found"));

	// The new role counts from the next request on, and so does its loss.
	let made = setup.admin.post(&theirs, change("make_admin")).await?;
	assert_eq!(made.status, StatusCode::NO_CONTENT);
	assert_eq!(user.overview().await?.body["can"]["manage_people"], true);
	let removed = user.post(&own, change("remove_admin")).await?;
	assert_eq!(removed.status, StatusCode::NO_CONTENT);
	let refused = setup.admin.post(&theirs, change("remove_admin")).await?;
	assert!(refused.is(StatusCode::FORBIDDEN, "admin_required"));
	user.post(&own, change("make_admin")).await?;
	setup.admin.post(&theirs, change("remove_admin")).await?;

	let signed_out = setup.admin.post(&theirs, change("sign_out")).await?;
	assert_eq!(signed_out.status, StatusCode::NO_CONTENT);
	assert_eq!(user.overview().await?.status, StatusCode::UNAUTHORIZED);
	assert_eq!(user.sign_in(&passkey).await?.status, StatusCode::NO_CONTENT);
	setup.admin.post(&theirs, change("disable")).await?;
	assert_eq!(user.overview().await?.status, StatusCode::UNAUTHORIZED);
	let refused = user.sign_in(&passkey).await?;
	assert!(refused.is(StatusCode::FORBIDDEN, "passkey_refused"));
	assert_eq!(
		setup.send_link("user@example.com").await?,
		StatusCode::NOT_FOUND
	);
	setup.admin.post(&theirs, change("enable")).await?;
	assert_eq!(user.sign_in(&passkey).await?.status, StatusCode::NO_CONTENT);

	let history = setup
		.admin
		.send(Method::GET, "/people/history", None)
		.await?;
	let events = history.body["events"].as_array().context("events")?;
	let kinds: Vec<_> = events
		.iter()
		.take(4)
		.map(|event| (event["kind"].as_str(), event["actor"].as_str()))
		.collect();
	let admin = Some("admin@example.com");
	assert_eq!(
		kinds,
		[
			(Some("enabled"), admin),
			(Some("disabled"), admin),
			(Some("signed_out"), admin),
			(Some("admin_removed"), admin),
		]
	);

	setup
		.fixture
		.sql("UPDATE edd_account.session SET verified_at = now() - interval '6 minutes'")
		.await?;
	let refused = setup.admin.post(&theirs, change("disable")).await?;
	assert!(refused.is(StatusCode::FORBIDDEN, "verify_again"));
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn two_administrators_cannot_remove_each_other() -> Result<()> {
	let mut setup = Setup::new().await?;
	let (mut other, _) = setup.fixture.enrolled("other@example.com").await?;
	setup
		.fixture
		.sql("UPDATE edd_account.account SET is_admin = true")
		.await?;
	let id = |person: Option<serde_json::Value>| {
		person.map(|person| format!("/people/{}", person["id"].as_str().unwrap()))
	};
	let first = id(setup.person("admin@example.com").await?).context("one")?;
	let second = id(setup.person("other@example.com").await?).context("the other")?;
	let change = || json!({"change": "remove_admin"});
	let (one, two) = tokio::join!(
		setup.admin.post(&second, change()),
		other.post(&first, change())
	);
	let mut statuses = [one?.status, two?.status];
	statuses.sort();
	assert_eq!(statuses, [StatusCode::NO_CONTENT, StatusCode::FORBIDDEN]);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn without_a_mail_server_the_administrator_gets_the_link() -> Result<()> {
	let mut setup = Setup::new().await?;
	setup.fixture.restart(|config| config.mail = None).await?;
	setup.admin.reload(&setup.fixture);
	let link = |answer: &crate::tests::Answer| {
		let link = answer.body["link"].as_str().context("a link")?;
		let token = link.strip_prefix(ENROLL).context("the page")?;
		anyhow::Ok(token.to_owned())
	};
	let body = json!({"email": "new@example.com", "name": "Test pilot"});
	let answer = setup.admin.post("/people", body).await?;
	assert_eq!(answer.status, StatusCode::CREATED);
	let mut user = setup.fixture.browser();
	let joined = user
		.enroll(&link(&answer)?, &mut Authenticator::new())
		.await?;
	assert_eq!(joined.status, StatusCode::NO_CONTENT);
	let person = setup.person("new@example.com").await?.context("a person")?;
	assert_eq!(
		person["is_verified"], false,
		"nobody sent it to the address"
	);

	let path = format!("/people/{}/link", person["id"].as_str().unwrap());
	let answer = setup.admin.send(Method::POST, &path, None).await?;
	let mut found = setup.fixture.browser();
	let recovered = found
		.enroll(&link(&answer)?, &mut Authenticator::new())
		.await?;
	assert_eq!(recovered.status, StatusCode::NO_CONTENT);
	assert_eq!(user.overview().await?.status, StatusCode::UNAUTHORIZED);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn only_administrators_send_links_and_failures_change_nothing() -> Result<()> {
	let mut setup = Setup::new().await?;
	let (mut user, _) = setup.fixture.enrolled("user@example.com").await?;
	let body = json!({"email": "new@example.com", "name": "Test pilot"});
	for answer in [
		user.post("/people", body).await?,
		user.send(Method::GET, "/people", None).await?,
		user.send(Method::GET, "/people/history", None).await?,
	] {
		assert!(answer.is(StatusCode::FORBIDDEN, "admin_required"));
	}
	assert_eq!(
		setup.invite("USER@example.com").await?,
		StatusCode::CONFLICT
	);
	for bad in [
		"",
		"nobody",
		"a@b@c",
		"\"a b\"@example.com",
		"\"a@b\"@example.com",
		"a b@example.com",
		"a@example.com\r\nBcc: b",
	] {
		assert_eq!(setup.invite(bad).await?, StatusCode::BAD_REQUEST, "{bad:?}");
	}

	setup.fixture.mail.refuse(true);
	assert_eq!(
		setup.invite("new@example.com").await?,
		StatusCode::BAD_GATEWAY
	);
	assert_eq!(
		setup.send_link("user@example.com").await?,
		StatusCode::BAD_GATEWAY
	);
	let failed = user
		.post("/email", json!({"email": "moved@example.com"}))
		.await?;
	assert!(failed.is(StatusCode::BAD_GATEWAY, "mail_failed"));
	let again = json!({"email": "moved@example.com"});
	let refused = user.post("/email", again).await?;
	assert!(refused.is(StatusCode::TOO_MANY_REQUESTS, "too_soon"));
	assert!(setup.person("new@example.com").await?.is_none());
	let links: Vec<i64> = setup
		.fixture
		.column("SELECT count(*) FROM edd_account.link")
		.await?;
	assert_eq!(links, [0]);
	setup.fixture.mail.refuse(false);

	// A link is built from the settings, whatever the request says.
	let forged = setup
		.admin
		.post_to(
			"evil.example.net",
			"/people",
			json!({"email": "new@example.com", "name": "Test pilot"}),
		)
		.await?;
	assert_eq!(forged.status, StatusCode::CREATED);
	let mail = setup.fixture.mail.next().await?;
	assert!(mail.word(ORIGIN).is_some() && !mail.text.contains("evil"));

	setup
		.fixture
		.sql("UPDATE edd_account.session SET verified_at = now() - interval '6 minutes'")
		.await?;
	let old = json!({"email": "later@example.com", "name": "Test pilot"});
	let refused = setup.admin.post("/people", old).await?;
	assert!(refused.is(StatusCode::FORBIDDEN, "verify_again"));
	assert!(setup.fixture.mail.take().is_none());
	Ok(())
}
