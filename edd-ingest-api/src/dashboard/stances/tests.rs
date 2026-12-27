//! Stances over HTTP, with two accounts in a database of their own.
use super::PATH;
use crate::{
	accounts_tests::{ORIGIN, signed_in},
	dashboard::{
		self,
		own::tests::{Setup, send},
	},
	event_ws::tests::Fixture,
};
use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

/// The one commander of the fixture.
const COMMANDER: &str = "synthetic";

fn press(name: &str, was: Option<&str>, stance: Option<&str>) -> Value {
	let kind = if name.contains('_') {
		"power"
	} else {
		"faction"
	};
	json!({"commander": COMMANDER, "changes": [{"kind": kind, "name": name, "was": was, "stance": stance}]})
}

async fn list(setup: &Setup, cookie: &str) -> Result<Value> {
	let (status, mut answer) = setup.send(cookie, Method::GET, PATH, &Value::Null).await?;
	assert_eq!(status, StatusCode::OK, "{answer}");
	assert_eq!(answer["kept"], "account");
	assert_eq!(answer["commander"], COMMANDER);
	Ok(answer["stances"].take())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn stances_belong_to_one_account_and_one_commander() -> Result<()> {
	let setup = Setup::new().await?;
	let user = signed_in(&setup.database, "user@example.com", false).await?;
	let admin = signed_in(&setup.database, "admin@example.com", true).await?;
	let support = press("edmund_mahon", None, Some("support"));
	let oppose = press("Étoile Test Union", None, Some("oppose"));
	for change in [&support, &oppose] {
		let (status, answer) = setup.send(&user, Method::PATCH, PATH, change).await?;
		assert_eq!(status, StatusCode::OK, "{answer}");
	}
	let kept = json!([
		{"kind": "power", "name": "edmund_mahon", "stance": "support"},
		{"kind": "faction", "name": "Étoile Test Union", "stance": "oppose"},
	]);
	assert_eq!(list(&setup, &user).await?, kept);

	// Not even an administrator sees them, or can have a page change them after signing in
	// beside it.
	assert_eq!(list(&setup, &admin).await?, json!([]));
	let mut theirs = support.clone();
	theirs["account"] = setup.account(&user).await?;
	let (status, answer) = setup.send(&admin, Method::PATCH, PATH, &theirs).await?;
	assert_eq!(
		(status, &answer["error"]),
		(StatusCode::CONFLICT, &json!("other_account"))
	);
	let (status, _) = setup.send(&admin, Method::PATCH, PATH, &oppose).await?;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(list(&setup, &user).await?, kept);

	// Another commander of the same account has a list of its own.
	setup
		.sql(
			"INSERT INTO edd_account.stance SELECT account_id, 'second', 'faction', 'Other', 'support'
			FROM edd_account.stance WHERE name = 'edmund_mahon'",
		)
		.await?;
	assert_eq!(list(&setup, &user).await?, kept);

	for (cookie, origin, status) in [
		(user.as_str(), None, 403),
		(user.as_str(), Some("https://evil.test"), 403),
		("", Some(ORIGIN), 401),
	] {
		let (answer, _) = send(
			&setup.fixture,
			cookie,
			origin,
			Method::PATCH,
			PATH,
			&support,
		)
		.await?;
		assert_eq!(answer, status, "{cookie} {origin:?}");
	}

	setup
		.sql("DELETE FROM edd_account.account WHERE email = 'user@example.com'")
		.await?;
	let mut db = setup.database.connect().await?;
	let left: i64 = sqlx::query_scalar("SELECT count(*) FROM edd_account.stance")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(left, 1);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn a_press_from_an_old_page_changes_nothing() -> Result<()> {
	let setup = Setup::new().await?;
	let user = signed_in(&setup.database, "user@example.com", false).await?;
	let expect = async |change: Value, code: u16, error: &str| {
		let (status, answer) = setup.send(&user, Method::PATCH, PATH, &change).await?;
		assert_eq!((status.as_u16(), &answer["error"]), (code, &json!(error)));
		anyhow::Ok(())
	};
	let change = async |name: &str, was, stance| {
		let (status, answer) = setup
			.send(&user, Method::PATCH, PATH, &press(name, was, stance))
			.await?;
		assert_eq!(status, StatusCode::OK, "{answer}");
		anyhow::Ok(answer["stances"].clone())
	};
	change("edmund_mahon", None, Some("support")).await?;
	let kept = change("edmund_mahon", Some("support"), Some("neither")).await?;
	assert_eq!(kept[0]["stance"], "neither");
	expect(
		press("edmund_mahon", None, Some("support")),
		409,
		"changed_elsewhere",
	)
	.await?;
	// One change that does not fit keeps the others out too.
	let mut both = press("Test Union", None, Some("support"));
	both["changes"]
		.as_array_mut()
		.unwrap()
		.push(json!({"kind": "power", "name": "edmund_mahon", "was": "oppose"}));
	expect(both, 409, "changed_elsewhere").await?;
	assert_eq!(list(&setup, &user).await?, kept);
	assert_eq!(
		change("edmund_mahon", Some("neither"), None).await?,
		json!([])
	);

	expect(
		press("\u{0}", None, Some("support")),
		400,
		"invalid_request",
	)
	.await?;
	let mut elsewhere = press("Test Union", None, Some("support"));
	elsewhere["commander"] = json!("nobody");
	expect(elsewhere, 404, "unknown_commander").await?;
	let path = format!("{PATH}?commander=nobody");
	let (status, _) = setup.send(&user, Method::GET, &path, &Value::Null).await?;
	assert_eq!(status, StatusCode::NOT_FOUND);
	assert_eq!(list(&setup, &user).await?, json!([]));
	Ok(())
}

#[tokio::test]
async fn without_accounts_the_browser_keeps_them() -> Result<()> {
	let options = dashboard::Options {
		trusted_devices: true,
		..Default::default()
	};
	let fixture = Fixture::with_options(&options, None).await;
	let (status, answer) = send(&fixture, "", None, Method::GET, PATH, &Value::Null).await?;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(
		answer,
		json!({"kept": "browser", "commander": COMMANDER, "most": 200})
	);
	Ok(())
}
