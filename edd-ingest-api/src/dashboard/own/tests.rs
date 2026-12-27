//! Requests about what belongs to one account, with accounts in a database of their own.
use crate::{
	accounts_tests::{ORIGIN, accounts},
	dashboard::{self, bookmarks::PATH},
	event_ws::tests::Fixture,
};
use anyhow::Result;
use axum::{
	body::{Body, to_bytes},
	http::{Method, Request, StatusCode, header},
};
use edd_accounts::Accounts;
use edd_test_support::TestDatabase;
use serde_json::{Value, json};
use tower::ServiceExt;

pub(crate) struct Setup {
	pub(crate) database: TestDatabase,
	pub(crate) fixture: Fixture,
	/// Keeps the pool of connections open.
	_accounts: Accounts,
}

impl Setup {
	pub(crate) async fn new() -> Result<Self> {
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

	/// Whose page has this cookie. Nil without a session.
	pub(crate) async fn account(&self, cookie: &str) -> Result<Value> {
		let (_, answer) =
			send(&self.fixture, cookie, None, Method::GET, PATH, &Value::Null).await?;
		let nobody = json!("00000000-0000-0000-0000-000000000000");
		Ok(answer.get("account").cloned().unwrap_or(nobody))
	}

	/// Sends it for whoever has the cookie, unless the body names an account.
	pub(crate) async fn send(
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

	pub(crate) async fn sql(&self, sql: &'static str) -> Result<()> {
		let mut db = self.database.connect().await?;
		sqlx::raw_sql(sql).execute(&mut db).await?;
		Ok(())
	}
}

pub(crate) async fn send(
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
