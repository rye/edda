//! Colony plans over HTTP, with two accounts in a database of their own.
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
use edd_accounts::MOST_COLONY_PLANS;
use serde_json::{Value, json};
use uuid::Uuid;

fn plan(id: &str, notes: &str) -> Value {
	json!({
		"version": 1, "id": id, "system": {"address": "10477373803", "name": "Test"}, "goal": null,
		"notes": notes, "reserve": null, "points": {"two": 0, "three": 0},
		"bodies": [{"id": 4, "orbit": 2}],
		"steps": [{"id": "a", "building": "civilian_outpost", "body": 4, "name": "", "layout": null,
			"state": "planned", "market": null}],
		"created_at": "2026-12-27T13:05:00.250Z", "updated_at": "2026-12-27T13:05:00.250Z",
	})
}

async fn listed(setup: &Setup, cookie: &str) -> Result<Vec<Value>> {
	let (status, answer) = setup.send(cookie, Method::GET, PATH, &Value::Null).await?;
	assert_eq!(status, StatusCode::OK, "{answer}");
	assert_eq!(
		(&answer["kept"], &answer["most"]),
		(&json!("account"), &json!(MOST_COLONY_PLANS))
	);
	Ok(answer["plans"].as_array().cloned().unwrap_or_default())
}

/// Saves a plan over the revision `was`, and returns the new one with the answer.
async fn save(
	setup: &Setup,
	cookie: &str,
	was: &Value,
	plan: &Value,
) -> Result<(Value, StatusCode, Value)> {
	let revision = json!(Uuid::new_v4());
	let body = json!({"was": was, "revision": revision, "plan": plan});
	let (status, answer) = setup.send(cookie, Method::PUT, PATH, &body).await?;
	Ok((revision, status, answer))
}

async fn remove(setup: &Setup, cookie: &str, id: &str, was: &Value) -> Result<(StatusCode, Value)> {
	let path = format!("{PATH}/remove");
	let body = json!({"id": id, "was": was});
	setup.send(cookie, Method::POST, &path, &body).await
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn plans_belong_to_one_account_alone() -> Result<()> {
	let setup = Setup::new().await?;
	let user = signed_in(&setup.database, "user@example.com", false).await?;
	let admin = signed_in(&setup.database, "admin@example.com", true).await?;
	let (revision, status, answer) =
		save(&setup, &user, &Value::Null, &plan("one", "Mine")).await?;
	assert_eq!(status, StatusCode::OK, "{answer}");
	let kept = vec![json!({"revision": revision, "plan": plan("one", "Mine")})];
	assert_eq!(listed(&setup, &user).await?, kept);

	// An administrator learns nothing about it, not even that this ID and revision exist.
	assert_eq!(listed(&setup, &admin).await?, Vec::<Value>::new());
	let (_, status, answer) = save(&setup, &admin, &revision, &plan("one", "Not mine")).await?;
	assert_eq!(
		(status, answer),
		(
			StatusCode::CONFLICT,
			json!({"error": "changed_elsewhere", "now": null})
		)
	);
	let (status, _) = remove(&setup, &admin, "one", &revision).await?;
	assert_eq!(status, StatusCode::OK);
	// The same ID is another plan for them.
	let (theirs, status, _) = save(&setup, &admin, &Value::Null, &plan("one", "Admin's")).await?;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(listed(&setup, &user).await?, kept);

	// A page that still shows the user, after the administrator signed in beside it.
	let shown = setup.account(&user).await?;
	for (method, path, body) in [
		(
			Method::PUT,
			PATH.to_owned(),
			json!({"account": shown, "was": theirs, "revision": Uuid::new_v4(), "plan": plan("one", "Mine")}),
		),
		(
			Method::POST,
			format!("{PATH}/remove"),
			json!({"account": shown, "id": "one", "was": theirs}),
		),
	] {
		let (status, answer) = setup.send(&admin, method, &path, &body).await?;
		assert_eq!(
			(status, &answer["error"]),
			(StatusCode::CONFLICT, &json!("other_account"))
		);
	}
	assert_eq!(listed(&setup, &admin).await?[0]["plan"]["notes"], "Admin's");
	assert_eq!(listed(&setup, &user).await?, kept);

	// Neither another site nor somebody without a session can change them.
	let new =
		json!({"account": shown, "was": null, "revision": Uuid::new_v4(), "plan": plan("two", "")});
	for (cookie, origin, status) in [
		(user.as_str(), None, 403),
		(user.as_str(), Some("https://evil.test"), 403),
		("", Some(ORIGIN), 401),
	] {
		for (method, path) in [
			(Method::PUT, PATH.to_owned()),
			(Method::POST, format!("{PATH}/remove")),
		] {
			let (answer, _) = send(&setup.fixture, cookie, origin, method, &path, &new).await?;
			assert_eq!(answer, status, "{cookie} {origin:?}");
		}
	}

	// They go with their account, and nobody else's do.
	setup
		.sql("DELETE FROM edd_account.account WHERE email = 'user@example.com'")
		.await?;
	let mut db = setup.database.connect().await?;
	let left: Vec<String> =
		sqlx::query_scalar("SELECT content->>'notes' FROM edd_account.colony_plan")
			.fetch_all(&mut db)
			.await?;
	assert_eq!(left, ["Admin's"]);
	setup
		.sql("UPDATE edd_account.account SET disabled_at = now()")
		.await?;
	let (_, status, _) = save(&setup, &admin, &theirs, &plan("one", "")).await?;
	assert_eq!(status, StatusCode::UNAUTHORIZED);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn two_devices_never_overwrite_each_other() -> Result<()> {
	let setup = Setup::new().await?;
	let user = signed_in(&setup.database, "user@example.com", false).await?;
	let (first, ..) = save(&setup, &user, &Value::Null, &plan("one", "First")).await?;
	let (second, status, _) = save(&setup, &user, &first, &plan("one", "Phone")).await?;
	assert_eq!(status, StatusCode::OK);

	// The other device still has the first one. It gets the plan that is there instead.
	let conflict = json!({
		"error": "changed_elsewhere", "now": {"revision": second, "plan": plan("one", "Phone")},
	});
	for was in [&first, &Value::Null] {
		let (_, status, answer) = save(&setup, &user, was, &plan("one", "PC")).await?;
		assert_eq!((status, &answer), (StatusCode::CONFLICT, &conflict));
	}
	let (status, answer) = remove(&setup, &user, "one", &first).await?;
	assert_eq!((status, &answer), (StatusCode::CONFLICT, &conflict));
	assert_eq!(listed(&setup, &user).await?[0]["plan"]["notes"], "Phone");

	// A request that comes twice, because its answer was lost, is no conflict.
	let again = json!({"was": first, "revision": second, "plan": plan("one", "Phone")});
	let (status, _) = setup.send(&user, Method::PUT, PATH, &again).await?;
	assert_eq!(status, StatusCode::OK);

	// Of two that arrive together, one is kept and the other one is told.
	let versions = [plan("one", "A"), plan("one", "B")];
	let (a, b) = tokio::join!(
		save(&setup, &user, &second, &versions[0]),
		save(&setup, &user, &second, &versions[1]),
	);
	let mut both = [a?.1, b?.1];
	both.sort();
	assert_eq!(both, [StatusCode::OK, StatusCode::CONFLICT]);

	// One that is gone doesn't come back by itself, and removing it twice is fine.
	let third = listed(&setup, &user).await?[0]["revision"].clone();
	for _ in 0..2 {
		let (status, _) = remove(&setup, &user, "one", &third).await?;
		assert_eq!(status, StatusCode::OK);
	}
	let (_, status, answer) = save(&setup, &user, &third, &plan("one", "PC")).await?;
	assert_eq!(
		(status, &answer["now"]),
		(StatusCode::CONFLICT, &Value::Null)
	);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn plans_have_limits() -> Result<()> {
	let setup = Setup::new().await?;
	let user = signed_in(&setup.database, "user@example.com", false).await?;
	let mut next = plan("one", "");
	next["version"] = json!(2);
	for wrong in [plan("one", "a\u{0}b"), plan("../one", ""), next] {
		let (_, status, answer) = save(&setup, &user, &Value::Null, &wrong).await?;
		assert_eq!(
			(status, &answer["error"]),
			(StatusCode::BAD_REQUEST, &json!("invalid_request"))
		);
	}
	let endless = plan("one", &"x".repeat(200_000));
	let (_, status, _) = save(&setup, &user, &Value::Null, &endless).await?;
	assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
	assert_eq!(listed(&setup, &user).await?, Vec::<Value>::new());

	for index in 0..MOST_COLONY_PLANS {
		let (_, status, _) = save(
			&setup,
			&user,
			&Value::Null,
			&plan(&format!("plan-{index}"), ""),
		)
		.await?;
		assert_eq!(status, StatusCode::OK);
	}
	let (_, status, answer) = save(&setup, &user, &Value::Null, &plan("one", "")).await?;
	assert_eq!(
		(status, &answer["error"]),
		(StatusCode::CONFLICT, &json!("too_many_colony_plans"))
	);
	// Those that are there can still be changed.
	let one = listed(&setup, &user).await?[0].clone();
	let mut changed = one["plan"].clone();
	changed["notes"] = json!("More");
	let (_, status, _) = save(&setup, &user, &one["revision"], &changed).await?;
	assert_eq!(status, StatusCode::OK);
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
	assert_eq!(
		(status, answer),
		(
			StatusCode::OK,
			json!({"kept": "browser", "most": MOST_COLONY_PLANS})
		)
	);
	let new = json!({"plan": plan("one", "")});
	let (status, _) = send(&fixture, "", None, Method::PUT, PATH, &new).await?;
	assert_eq!(status, StatusCode::NOT_FOUND);
	Ok(())
}
