//! Moving accounts from one sign-in domain to another.
use crate::{
	config::Site,
	tests::{Authenticator, Browser, Fixture, ORIGIN},
};
use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::json;

const OLD: &str = "https://old.example.net";

fn passkey(origin: &'static str, domain: &'static str) -> Authenticator {
	let mut passkey = Authenticator::new();
	(passkey.origin, passkey.domain) = (origin, domain);
	passkey
}

/// The code for a move, which the browser would carry to the new address.
async fn code(browser: &mut Browser) -> Result<String> {
	let answer = browser.post("/move", json!({})).await?;
	assert_eq!(answer.status, StatusCode::OK);
	let url = answer.body["url"].as_str().context("an address")?;
	let code = url.strip_prefix("https://app.example.com/enroll#");
	Ok(code.context("the configured address")?.to_owned())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
#[expect(
	clippy::too_many_lines,
	reason = "Each step of this scenario needs the state that the steps before it left"
)]
async fn an_account_moves_to_a_new_domain_with_its_passkey() -> Result<()> {
	let mut fixture = Fixture::new().await?;
	let site = Site {
		domain: "old.example.net".into(),
		origin: OLD.into(),
	};
	fixture
		.restart(|config| {
			(config.domain, config.origin) = (site.domain.clone(), site.origin.clone());
		})
		.await?;
	let mut old = passkey(OLD, "old.example.net");
	let mut before = fixture.browser();
	let link = fixture.link("one@example.com").await?;
	before.enroll(&link, &mut old).await?;
	let mut left = passkey(OLD, "old.example.net");
	let mut other = fixture.browser();
	let link = fixture.link("two@example.com").await?;
	other.enroll(&link, &mut left).await?;
	let overview = before.overview().await?.body;
	assert!(overview["moved"].is_null());
	let refused = before.post("/move", json!({})).await?;
	assert!(refused.is(StatusCode::NOT_FOUND, "not_found"));

	fixture
		.restart(|config| {
			(config.domain, config.origin) = ("example.com".into(), ORIGIN.into());
			config.earlier = vec![site];
		})
		.await?;
	before.reload(&fixture);
	other.reload(&fixture);
	let moved = before.overview().await?.body["moved"].clone();
	assert_eq!(moved, json!({"origin": ORIGIN, "is_ready": false}));

	// Only the new address takes the code, only as it was, and only for a minute.
	let mut after = fixture.browser();
	let mut new = Authenticator::new();
	let first = code(&mut before).await?;
	let ask = |code: &str| json!({"link": code, "name": "Laptop"});
	let refused = before.post("/enroll/start", ask(&first)).await?;
	assert!(refused.is(StatusCode::FORBIDDEN, "wrong_origin"));
	let mut altered = first.clone().into_bytes();
	altered[0] = if altered[0] == b'A' { b'B' } else { b'A' };
	let refused = after
		.post("/enroll/start", ask(std::str::from_utf8(&altered)?))
		.await?;
	assert!(refused.is(StatusCode::GONE, "link_invalid"));
	let lifetime: Vec<i32> = fixture
		.column(
			"SELECT extract(epoch FROM expires_at - created_at)::integer \
			FROM edd_account.link",
		)
		.await?;
	assert_eq!(lifetime, [60]);
	fixture
		.sql("UPDATE edd_account.link SET expires_at = now()")
		.await?;
	let refused = after.post("/enroll/start", ask(&first)).await?;
	assert!(refused.is(StatusCode::GONE, "link_invalid"));

	let second = code(&mut before).await?;
	let shown = after.post("/link", json!({"link": second})).await?.body;
	assert_eq!(
		(&shown["purpose"], &shown["email"]),
		(&json!("move"), &json!("one@example.com"))
	);
	let answer = after.enroll(&second, &mut new).await?;
	assert_eq!(answer.status, StatusCode::NO_CONTENT);
	assert!(!after.is_signed_in(), "the code signs nobody in");
	let refused = after.post("/enroll/start", ask(&second)).await?;
	assert!(refused.is(StatusCode::GONE, "link_invalid"));

	// Each passkey works on its own domain, for the same account.
	assert_eq!(after.sign_in(&new).await?.status, StatusCode::NO_CONTENT);
	assert_eq!(before.sign_in(&old).await?.status, StatusCode::NO_CONTENT);
	let [here, there] = [after.overview().await?.body, before.overview().await?.body];
	assert_eq!(here["account"], there["account"]);
	assert_eq!(here["account"]["id"], overview["account"]["id"]);
	assert!(here["moved"].is_null());
	assert_eq!(there["moved"]["is_ready"], true);
	for (browser, wrong) in [(&mut after, &old), (&mut before, &new)] {
		let refused = browser.sign_in(wrong).await?;
		assert!(refused.is(StatusCode::FORBIDDEN, "passkey_refused"));
	}
	assert_eq!(before.verify(&old).await?.status, StatusCode::NO_CONTENT);

	// After the move, the earlier address is gone.
	fixture.restart(|config| config.earlier.clear()).await?;
	for browser in [&mut before, &mut other, &mut after] {
		browser.reload(&fixture);
	}
	let sessions = after.overview().await?.body["sessions"].clone();
	assert_eq!(sessions.as_array().map(Vec::len), Some(1));
	for browser in [&mut before, &mut other] {
		let refused = browser.overview().await?;
		assert!(refused.is(StatusCode::FORBIDDEN, "wrong_origin"));
		// Without an origin, the session itself is refused.
		browser.forget_origin();
		let refused = browser.send(Method::GET, "", None).await?;
		assert!(refused.is(StatusCode::UNAUTHORIZED, "signed_out"));
	}
	let link = fixture.link("two@example.com").await?;
	let mut back = fixture.browser();
	let answer = back.enroll(&link, &mut Authenticator::new()).await?;
	assert_eq!(answer.status, StatusCode::NO_CONTENT);
	assert_eq!(
		back.overview().await?.body["account"]["email"],
		"two@example.com"
	);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn signing_out_ends_the_code_for_a_move() -> Result<()> {
	let mut fixture = Fixture::new().await?;
	let site = Site {
		domain: "old.example.net".into(),
		origin: OLD.into(),
	};
	fixture
		.restart(|config| {
			(config.domain, config.origin) = (site.domain.clone(), site.origin.clone());
		})
		.await?;
	let mut old = fixture.browser();
	let link = fixture.link("one@example.com").await?;
	old.enroll(&link, &mut passkey(OLD, "old.example.net"))
		.await?;
	fixture
		.restart(|config| {
			(config.domain, config.origin) = ("example.com".into(), ORIGIN.into());
			config.earlier = vec![site];
		})
		.await?;
	old.reload(&fixture);
	let code = code(&mut old).await?;
	let answer = old.post("/sign-out", json!({})).await?;
	assert_eq!(answer.status, StatusCode::NO_CONTENT);
	let ask = json!({"link": code, "name": "Laptop"});
	let refused = fixture.browser().post("/enroll/start", ask).await?;
	assert!(refused.is(StatusCode::GONE, "link_invalid"));
	Ok(())
}
