//! Bookmarks over HTTP, with two accounts in a database of their own.
use super::PATH;
use crate::{
	accounts_tests::{ORIGIN, accounts, signed_in},
	dashboard,
	event_ws::tests::Fixture,
};
use anyhow::Result;
use axum::{
	body::{Body, to_bytes},
	http::{Method, Request, StatusCode, header},
};
use edd_accounts::{Accounts, MOST_BOOKMARKS};
use edd_test_support::TestDatabase;
use serde_json::{Value, json};
use tower::ServiceExt;

struct Setup {
	database: TestDatabase,
	fixture: Fixture,
	/// Keeps the pool of connections open.
	_accounts: Accounts,
}

impl Setup {
	async fn new() -> Result<Self> {
		let (database, accounts) = accounts().await?;
		let options = dashboard::Options {
			accounts: Some(accounts.clone()),
			..Default::default()
		};
		Ok(Self {
			database,
			fixture: Fixture::with_options(&options, None).await,
			_accounts: accounts,
		})
	}

	/// Whose bookmarks a page with this cookie shows. Nil without a session.
	async fn account(&self, cookie: &str) -> Result<Value> {
		let (_, answer) =
			send(&self.fixture, cookie, None, Method::GET, PATH, &Value::Null).await?;
		let nobody = json!("00000000-0000-0000-0000-000000000000");
		Ok(answer.get("account").cloned().unwrap_or(nobody))
	}

	/// Sends it for whoever has the cookie, unless the body names an account.
	async fn send(
		&self,
		cookie: &str,
		method: Method,
		path: &str,
		body: &Value,
	) -> Result<(StatusCode, Value)> {
		let origin = Some(ORIGIN);
		let mut body = body.clone();
		if body.is_object() && body.get("account").is_none() {
			body["account"] = self.account(cookie).await?;
		}
		let body = &body;
		send(&self.fixture, cookie, origin, method, path, body).await
	}

	async fn list(&self, cookie: &str) -> Result<Vec<Value>> {
		let (status, answer) = self.send(cookie, Method::GET, PATH, &Value::Null).await?;
		assert_eq!(status, StatusCode::OK, "{answer}");
		assert_eq!(answer["kept"], "account");
		Ok(answer["bookmarks"].as_array().cloned().unwrap_or_default())
	}

	async fn sql(&self, sql: &'static str) -> Result<()> {
		let mut db = self.database.connect().await?;
		sqlx::raw_sql(sql).execute(&mut db).await?;
		Ok(())
	}
}

async fn send(
	fixture: &Fixture,
	cookie: &str,
	origin: Option<&str>,
	method: Method,
	path: &str,
	body: &Value,
) -> Result<(StatusCode, Value)> {
	let mut request = Request::builder()
		.method(method)
		.uri(path)
		.header(header::HOST, "api.internal.test")
		.header(header::COOKIE, cookie);
	if let Some(origin) = origin {
		request = request.header(header::ORIGIN, origin);
	}
	let body = if body.is_null() {
		Body::empty()
	} else {
		Body::from(body.to_string())
	};
	let response = fixture.routes.clone().oneshot(request.body(body)?).await?;
	assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
	let status = response.status();
	let body = to_bytes(response.into_body(), 4 << 20).await?;
	Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

fn system(address: usize) -> Value {
	json!({
		"place": format!("system-{address}"), "name": "Test", "system_address": address.to_string(),
		"system_name": "Test", "position": [address, 0.03125, -4], "title": "Test", "color": "blue",
	})
}

fn removed() -> String {
	format!("{PATH}/remove")
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn bookmarks_belong_to_one_account_alone() -> Result<()> {
	let setup = Setup::new().await?;
	let user = signed_in(&setup.database, "user@example.com", false).await?;
	let admin = signed_in(&setup.database, "admin@example.com", true).await?;
	let new = json!({"bookmarks": [system(1), system(2)]});
	let (status, added) = setup.send(&user, Method::POST, PATH, &new).await?;
	assert_eq!(status, StatusCode::OK, "{added}");
	assert_eq!(added["bookmarks"].as_array().map(Vec::len), Some(2));
	assert_eq!(setup.list(&user).await?.len(), 2);

	// Not even an administrator sees them, and the same place is another bookmark for them.
	assert_eq!(setup.list(&admin).await?, Vec::<Value>::new());
	let change = json!({"places": ["system-1"], "title": "Not mine"});
	let (status, changed) = setup.send(&admin, Method::PATCH, PATH, &change).await?;
	assert_eq!(
		(status, &changed["bookmarks"]),
		(StatusCode::OK, &json!([]))
	);
	let both = json!({"places": ["system-1", "system-2"]});
	let (status, _) = setup.send(&admin, Method::POST, &removed(), &both).await?;
	assert_eq!(status, StatusCode::OK);
	let own = json!({"bookmarks": [system(1)]});
	setup.send(&admin, Method::POST, PATH, &own).await?;
	let kept = setup.list(&user).await?;
	assert_eq!(kept.len(), 2);
	assert!(kept.iter().all(|one| one["title"] == "Test"), "{kept:?}");

	// A page that still shows the user, after the administrator signed in beside it.
	let shown = setup.account(&user).await?;
	for (method, path, mut body) in [
		(
			Method::POST,
			PATH.to_owned(),
			json!({"bookmarks": [system(3)]}),
		),
		(Method::PATCH, PATH.to_owned(), change),
		(Method::POST, removed(), both),
	] {
		body["account"] = shown.clone();
		let (status, answer) = setup.send(&admin, method, &path, &body).await?;
		assert_eq!(
			(status, &answer["error"]),
			(StatusCode::CONFLICT, &json!("other_account"))
		);
	}
	assert_eq!(setup.list(&admin).await?.len(), 1);
	assert_eq!(setup.list(&user).await?, kept);

	// Neither another site nor somebody without a session can change them.
	for (cookie, origin, status) in [
		(user.as_str(), None, 403),
		(user.as_str(), Some("https://evil.test"), 403),
		("", Some(ORIGIN), 401),
	] {
		for (method, path) in [(Method::POST, PATH), (Method::PATCH, PATH)] {
			let (answer, _) = send(&setup.fixture, cookie, origin, method, path, &own).await?;
			assert_eq!(answer, status, "{cookie} {origin:?}");
		}
	}

	// They go with their account, and nobody else's do.
	setup
		.sql("DELETE FROM edd_account.account WHERE email = 'user@example.com'")
		.await?;
	let (status, _) = setup.send(&user, Method::GET, PATH, &Value::Null).await?;
	assert_eq!(status, StatusCode::UNAUTHORIZED);
	assert_eq!(setup.list(&admin).await?.len(), 1);
	let mut db = setup.database.connect().await?;
	let left: i64 = sqlx::query_scalar("SELECT count(*) FROM edd_account.bookmark")
		.fetch_one(&mut db)
		.await?;
	assert_eq!(left, 1);
	setup
		.sql("UPDATE edd_account.account SET disabled_at = now()")
		.await?;
	let (status, _) = setup.send(&admin, Method::POST, PATH, &own).await?;
	assert_eq!(status, StatusCode::UNAUTHORIZED);
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn a_library_can_be_changed_and_has_a_limit() -> Result<()> {
	let setup = Setup::new().await?;
	let user = signed_in(&setup.database, "user@example.com", false).await?;
	let mut old = system(1);
	old["added_at_unix"] = json!(1_700_000_000);
	old["tags"] = json!(["Farm", "Raw"]);
	old["note"] = json!("Two\nlines");
	let new = json!({"bookmarks": [old, system(2)]});
	setup.send(&user, Method::POST, PATH, &new).await?;
	let list = setup.list(&user).await?;
	assert_eq!(list[1]["position"], json!([1.0, 0.03125, -4.0]));
	assert_eq!(list[1]["added_at_unix"], 1_700_000_000);

	// Adding a place again keeps what its owner wrote.
	let again = json!({"bookmarks": [system(1)]});
	let (_, answer) = setup.send(&user, Method::POST, PATH, &again).await?;
	assert_eq!(answer["bookmarks"][0]["note"], "Two\nlines");

	let change = json!({
		"places": ["system-1", "system-2", "system-3"], "color": "red",
		"add_tags": ["farm", "Later"], "remove_tags": ["RAW"],
	});
	let (status, answer) = setup.send(&user, Method::PATCH, PATH, &change).await?;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(answer["bookmarks"].as_array().map(Vec::len), Some(2));
	let list = setup.list(&user).await?;
	assert_eq!(list[0]["tags"], json!(["farm", "Later"]));
	assert_eq!(list[1]["tags"], json!(["Farm", "Later"]));
	assert_eq!(
		(&list[1]["color"], &list[1]["note"]),
		(&json!("red"), &json!("Two\nlines"))
	);

	// A change that does not fit everywhere changes nothing.
	let tags: Vec<_> = (0..11).map(|tag| tag.to_string()).collect();
	let change = json!({"places": ["system-1", "system-2"], "add_tags": tags, "title": "New"});
	let (status, answer) = setup.send(&user, Method::PATCH, PATH, &change).await?;
	assert_eq!(
		(status, &answer["error"]),
		(StatusCode::BAD_REQUEST, &json!("invalid_request"))
	);
	assert_eq!(setup.list(&user).await?, list);

	let fill = |from, until| json!({"bookmarks": (from..until).map(system).collect::<Vec<_>>()});
	let too_many = fill(3, MOST_BOOKMARKS + 2);
	let (status, answer) = setup.send(&user, Method::POST, PATH, &too_many).await?;
	assert_eq!(
		(status, &answer["error"]),
		(StatusCode::CONFLICT, &json!("too_many_bookmarks"))
	);
	assert_eq!(setup.list(&user).await?.len(), 2);
	let (status, _) = setup
		.send(&user, Method::POST, PATH, &fill(1, MOST_BOOKMARKS + 1))
		.await?;
	assert_eq!(status, StatusCode::OK);
	let all = setup.list(&user).await?;
	assert_eq!(all.len(), MOST_BOOKMARKS);
	for (path, body, status) in [
		(PATH, fill(1, MOST_BOOKMARKS + 2), 400),
		(PATH, json!({"bookmarks": []}), 400),
		(
			PATH,
			json!({"bookmarks": [{"note": "x".repeat(1 << 20)}]}),
			413,
		),
		(&removed(), json!({"places": ["system-01"]}), 400),
	] {
		let (answer, _) = setup.send(&user, Method::POST, path, &body).await?;
		assert_eq!(answer, status);
	}
	let places: Vec<_> = all.iter().map(|one| &one["place"]).collect();
	let (status, _) = setup
		.send(&user, Method::POST, &removed(), &json!({"places": places}))
		.await?;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(setup.list(&user).await?, Vec::<Value>::new());
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn nothing_that_was_written_gets_lost() -> Result<()> {
	let setup = Setup::new().await?;
	let user = signed_in(&setup.database, "user@example.com", false).await?;
	let mut old = system(1);
	old["added_at_unix"] = json!(1_700_000_000);
	old["tags"] = json!(["Farm"]);
	let new = json!({"bookmarks": [old, system(2)]});
	setup.send(&user, Method::POST, PATH, &new).await?;

	// Two devices wrote something else over the same title.
	let mine = json!({"places": ["system-1"], "title": "Mine", "was": {"title": "Test"}});
	let (status, _) = setup.send(&user, Method::PATCH, PATH, &mine).await?;
	assert_eq!(status, StatusCode::OK);
	let stale = json!({"places": ["system-1"], "title": "Stale", "was": {"title": "Test"}});
	let (status, answer) = setup.send(&user, Method::PATCH, PATH, &stale).await?;
	assert_eq!(
		(status, &answer["error"]),
		(StatusCode::CONFLICT, &json!("changed_elsewhere"))
	);
	assert_eq!(setup.list(&user).await?[1]["title"], "Mine");

	// What PostgreSQL can't keep never reaches it, and takes no time.
	let endless: Vec<_> = (0..20_000).map(|tag| tag.to_string()).collect();
	let mut late = system(3);
	late["added_at_unix"] = json!(i64::MAX);
	for (method, body) in [
		(
			Method::PATCH,
			json!({"places": ["system-1"], "remove_tags": ["\u{0}"]}),
		),
		(
			Method::PATCH,
			json!({"places": ["system-1"], "remove_tags": endless}),
		),
		(Method::POST, json!({"bookmarks": [late]})),
	] {
		let (status, _) = setup.send(&user, method, PATH, &body).await?;
		assert_eq!(status, StatusCode::BAD_REQUEST);
	}

	// What was removed comes back in the answer, so that it can be added again as it was.
	let before = setup.list(&user).await?;
	let one = json!({"places": ["system-1", "system-9"]});
	let (_, gone) = setup.send(&user, Method::POST, &removed(), &one).await?;
	assert_eq!(gone["bookmarks"], json!([before[1]]));
	setup.send(&user, Method::POST, PATH, &gone).await?;
	assert_eq!(setup.list(&user).await?, before);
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
		(status, &answer["kept"]),
		(StatusCode::OK, &json!("browser"))
	);
	let new = json!({"bookmarks": [system(1)]});
	let (status, _) = send(&fixture, "", None, Method::POST, PATH, &new).await?;
	assert_eq!(status, StatusCode::NOT_FOUND);
	Ok(())
}
