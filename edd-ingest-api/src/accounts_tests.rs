//! The dashboard with accounts: what a session opens, and what it doesn't.
use crate::{
	dashboard,
	event_ws::tests::{Fixture, READER},
};
use anyhow::{Context, Result};
use axum::{
	body::Body,
	http::{Method, Request, Response, StatusCode, header},
};
use edd_test_support::TestDatabase;
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tower::ServiceExt;

pub(crate) const ORIGIN: &str = "https://app.example.com";
const FEED: &str = "/v1/dashboard/galaxy/density";
const EDDN: &str = "/v1/dashboard/eddn";
const REPORT: &str = "/v1/dashboard/galaxy/write-timing";
const SEARCHES: &str = "/v1/dashboard/galaxy/search-requests";
const MAINTENANCE: &str = "/v1/dashboard/maintenance";

/// Accounts in a database of their own.
pub(crate) async fn accounts() -> Result<(TestDatabase, edd_accounts::Accounts)> {
	let mut database = TestDatabase::create().await?;
	let mut db = database.connect().await?;
	let login = format!("{}_api", database.name());
	database.register_role_cleanup(vec![login.clone()])?;
	sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {login} LOGIN")))
		.execute(&mut db)
		.await?;
	edd_accounts::install(&mut db, &login).await?;
	let config = serde_json::from_value(serde_json::json!({
		"database": database.name(), "user": login,
		"domain": "example.com", "origin": ORIGIN,
	}))?;
	let accounts = edd_accounts::Accounts::open(&config).await?;
	Ok((database, accounts))
}

/// A session's cookie, as if its user had signed in.
pub(crate) async fn signed_in(
	database: &TestDatabase,
	email: &str,
	is_admin: bool,
) -> Result<String> {
	// 32 zero bytes with a distinct end, in the text form of a token.
	let token = format!("{}{}", "A".repeat(40), if is_admin { "BBA" } else { "CCA" });
	let mut db = database.connect().await?;
	sqlx::query(
		"WITH a AS (INSERT INTO edd_account.account(email, name, is_admin)
			VALUES ($1, 'Test pilot', $2) RETURNING id),
		p AS (INSERT INTO edd_account.passkey(account_id, domain, credential_id, name, credential)
			SELECT id, 'example.com', convert_to($1, 'UTF8'), 'Laptop', '{}' FROM a
			RETURNING id, account_id)
		INSERT INTO edd_account.session(token_hash, account_id, passkey_id, device, expires_at)
		SELECT $3, account_id, id, 'Test', now() + interval '1 hour' FROM p",
	)
	.bind(email)
	.bind(is_admin)
	.bind(Sha256::digest(&token).as_slice())
	.execute(&mut db)
	.await?;
	Ok(format!("__Host-eddington_session={token}"))
}

struct Setup {
	database: TestDatabase,
	fixture: Fixture,
	accounts: edd_accounts::Accounts,
}

impl Setup {
	async fn new() -> Result<Self> {
		let (database, accounts) = accounts().await?;
		let options = dashboard::Options {
			accounts: Some(accounts.clone()),
			..Default::default()
		};
		Ok(Self {
			fixture: Fixture::with_options(&options, None).await,
			accounts,
			database,
		})
	}

	async fn send(
		&self,
		method: Method,
		path: &str,
		headers: &[(&str, &str)],
	) -> Result<Response<Body>> {
		let mut request = Request::builder()
			.method(method)
			.uri(path)
			.header(header::HOST, "api.internal.test");
		for (name, value) in headers {
			request = request.header(*name, *value);
		}
		let routes = self.fixture.routes.clone();
		Ok(routes.oneshot(request.body(Body::from("{}"))?).await?)
	}
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn only_a_session_opens_the_dashboard() -> Result<()> {
	let setup = Setup::new().await?;
	let user = signed_in(&setup.database, "user@example.com", false).await?;
	let admin = signed_in(&setup.database, "admin@example.com", true).await?;
	let reader = format!("Bearer {READER}");
	let same = ("origin", ORIGIN);
	let json = ("content-type", "application/json");
	for (method, path, headers, status) in [
		(Method::GET, FEED, vec![], 401),
		// A dashboard server that still trusts every device sends this token.
		(
			Method::GET,
			FEED,
			vec![("authorization", reader.as_str())],
			401,
		),
		(Method::GET, FEED, vec![("cookie", user.as_str())], 200),
		(
			Method::GET,
			FEED,
			vec![("cookie", user.as_str()), same],
			200,
		),
		(
			Method::GET,
			FEED,
			vec![("cookie", user.as_str()), ("origin", "https://evil.test")],
			403,
		),
		(
			Method::GET,
			FEED,
			vec![("cookie", user.as_str()), ("sec-fetch-site", "cross-site")],
			403,
		),
		// The MCP server reads EDDN and the database's own reports with its token.
		(
			Method::GET,
			EDDN,
			vec![("authorization", reader.as_str())],
			200,
		),
		(
			Method::GET,
			REPORT,
			vec![("authorization", reader.as_str())],
			200,
		),
		(
			Method::GET,
			REPORT,
			vec![("authorization", "Bearer wrong")],
			401,
		),
		// The report about searches is not among them.
		(
			Method::GET,
			SEARCHES,
			vec![("authorization", reader.as_str())],
			401,
		),
		(Method::GET, SEARCHES, vec![], 401),
		(Method::GET, REPORT, vec![("cookie", user.as_str())], 403),
		(Method::GET, REPORT, vec![("cookie", admin.as_str())], 200),
		(
			Method::POST,
			MAINTENANCE,
			vec![("cookie", admin.as_str()), json],
			403,
		),
		(
			Method::POST,
			MAINTENANCE,
			vec![("cookie", user.as_str()), same, json],
			403,
		),
		(
			Method::POST,
			MAINTENANCE,
			vec![("authorization", reader.as_str()), same, json],
			401,
		),
		// Past the access check, the empty request itself is refused.
		(
			Method::POST,
			MAINTENANCE,
			vec![("cookie", admin.as_str()), same, json],
			400,
		),
	] {
		let response = setup.send(method.clone(), path, &headers).await?;
		assert_eq!(response.status(), status, "{method} {path} {headers:?}");
		assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
	}
	// Tools and collectors are not people, so their routes stay as they were.
	for (credential, status) in [
		(("authorization", reader.as_str()), 200),
		(("cookie", admin.as_str()), 401),
	] {
		let response = setup
			.send(Method::GET, "/v1/commander/context", &[credential])
			.await?;
		assert_eq!(response.status(), status);
	}
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn only_administrators_read_how_the_installation_runs() -> Result<()> {
	let setup = Setup::new().await?;
	let user = signed_in(&setup.database, "user@example.com", false).await?;
	let admin = signed_in(&setup.database, "admin@example.com", true).await?;
	for method in [Method::GET, Method::HEAD] {
		for (path, for_users) in [
			("/v1/dashboard/database", false),
			("/v1/dashboard/eddn", false),
			("/v1/dashboard/eddn/capture", false),
			("/v1/dashboard/galaxy/coverage", false),
			("/v1/dashboard/galaxy/imports", false),
			("/v1/dashboard/galaxy/query-performance", false),
			("/v1/dashboard/galaxy/search-requests", false),
			("/v1/dashboard/galaxy/tiles", false),
			("/v1/dashboard/galaxy/write-timing", false),
			("/v1/dashboard/galaxy/density", true),
			("/v1/dashboard/commanders", true),
			("/v1/dashboard/commander/context", true),
			("/v1/dashboard/commander/inventory", true),
		] {
			for (cookie, allowed) in [(&user, for_users), (&admin, true)] {
				let answer = setup
					.send(method.clone(), path, &[("cookie", cookie)])
					.await?;
				let refused = answer.status() == StatusCode::FORBIDDEN;
				assert_eq!(refused, !allowed, "{method} {path} {}", answer.status());
				if refused && method == Method::GET {
					let body = axum::body::to_bytes(answer.into_body(), 1024).await?;
					assert_eq!(&body[..], br#"{"error":"admin_required"}"#);
				}
			}
		}
	}
	// What a dashboard server asks for the feeds that it answers itself.
	for (cookie, status) in [(&user, 403), (&admin, 204)] {
		let request = Request::get("/v1/account/session/maintenance")
			.header(header::COOKIE, cookie)
			.body(Body::empty())?;
		let answer = setup.accounts.routes().oneshot(request).await?;
		assert_eq!(answer.status(), status);
	}
	Ok(())
}

#[tokio::test]
#[ignore = "disposable PostgreSQL database"]
async fn streams_end_with_their_session() -> Result<()> {
	let setup = Setup::new().await?;
	let cookie = signed_in(&setup.database, "user@example.com", false).await?;
	let signed_in = [("cookie", cookie.as_str()), ("origin", ORIGIN)];
	let mut sockets = Vec::new();
	let mut events = Vec::new();
	for path in ["/v1/dashboard/events", "/v1/dashboard/announcements"] {
		let socket = format!("{path}/ws");
		for refused in [&[][..], &signed_in[..1], &signed_in[1..]] {
			setup.fixture.connect(&socket, refused).await.unwrap_err();
		}
		let mut socket = setup.fixture.connect(&socket, &signed_in).await?;
		socket.next().await.context("the first frame")??;
		sockets.push(socket);
		let response = setup.send(Method::GET, path, &signed_in).await?;
		assert_eq!(response.status(), StatusCode::OK);
		let mut stream = response.into_body().into_data_stream();
		stream.next().await.context("the first event")??;
		events.push(stream);
	}

	let sign_out = Request::post("/v1/account/sign-out")
		.header(header::COOKIE, &cookie)
		.header(header::ORIGIN, ORIGIN)
		.body(Body::empty())?;
	let answer = setup.accounts.routes().oneshot(sign_out).await?;
	assert_eq!(answer.status(), StatusCode::NO_CONTENT);
	tokio::time::timeout(Duration::from_secs(2), async {
		for socket in &mut sockets {
			while let Some(Ok(message)) = socket.next().await {
				if message.is_close() {
					break;
				}
			}
		}
		for stream in &mut events {
			while stream.next().await.is_some() {}
		}
	})
	.await
	.context("a stream outlived its session")?;
	setup
		.fixture
		.connect("/v1/dashboard/events/ws", &signed_in)
		.await
		.unwrap_err();
	Ok(())
}
