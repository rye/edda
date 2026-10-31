//! Isolated real MCP -> independent HTTP -> restricted SQL admission proof.
#[path = "../../../crates/edda-catalog/tests/common/mod.rs"]
mod common;
#[allow(dead_code)]
#[path = "../../../crates/edda-cache/tests/support/mod.rs"]
mod fixture;
#[path = "../../../crates/edda-ingestion/tests/common/resources.rs"]
mod resources;
mod support;
use anyhow::{Result, ensure};
use edda_domain::PositionLy;
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use support::{Client, TemporaryToken};

struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn serve(app: axum::Router) -> Result<(String, Server)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((base, Server(task)))
}
fn args(material: &str, radius: f64) -> Value {
    json!({"material":material,"radius_ly":radius,"center_ly":{"x":0,"y":0,"z":0}})
}
async fn mcp(
    token: &TemporaryToken,
    demand: &TemporaryToken,
    database: &str,
    user: &str,
    base: &str,
) -> Result<Client> {
    Client::start(
        &token.0,
        database,
        user,
        &[
            "--demand-server",
            base,
            "--demand-token-file",
            demand.0.to_str().unwrap(),
            "--allow-demand-loopback-http",
        ],
    )
    .await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL, restricted controller and MCP protocol hydration proof"]
async fn query_results_survive_admission_retries_rejection_timeout_auth_failure_and_cancellation()
-> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let cache_login = format!("{}_cache_login", database.name());
    let reader_login = format!("{}_reader_login", database.name());
    let mut cleanup = roles.names();
    cleanup.extend([cache_login.clone(), reader_login.clone()]);
    database.register_role_cleanup(cleanup)?;
    let mut admin = database.connect().await?;
    edda_runtime::migrate(&mut admin).await?;
    let _resources = resources::ResourceFixture::install(&mut admin).await?;
    let mut policy = fixture::policy();
    policy.requests_per_minute = 2;
    edda_cache::configure(&mut admin, &policy, None).await?;
    let public = common::Extract::for_system(
        42,
        "Public",
        PositionLy {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        json!([common::body(
            1,
            "Public 1",
            json!([]),
            json!({"polonium":0.5})
        )]),
        "mcp-hydration-public",
    )?;
    edda_catalog::load_extract(&mut admin, &public.0).await?;
    edda_runtime::configure_roles(&mut admin, &roles).await?;
    edda_runtime::authorize_login(&mut admin, &cache_login, "cache").await?;
    edda_runtime::authorize_login(&mut admin, &reader_login, "reader").await?;
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(
            PgConnectOptions::new()
                .database(database.name())
                .username(&cache_login),
        )
        .await?;
    edda_runtime::verify_cache_service(&mut *pool.acquire().await?).await?;
    let api = TemporaryToken::new("synthetic-mcp-ingestion-credential")?;
    let demand = TemporaryToken::new("synthetic-mcp-demand-credential")?;
    let app = edda_cache::http::router(
        pool.clone(),
        edda_cache::AuthScope::authenticated(
            "server-bound-principal",
            policy.commander_id.clone(),
        )?,
        "synthetic-mcp-demand-credential",
    )
    .await?;
    let (base, server) = serve(app).await?;
    let mut client = mcp(&api, &demand, database.name(), &reader_login, &base).await?;
    let tools = client.request("tools/list", json!({})).await?;
    let tools = tools["tools"].as_array().unwrap();
    ensure!(
        tools.iter().find(|t| t["name"] == "search_bodies").unwrap()["annotations"]["readOnlyHint"]
            == false
    );
    ensure!(
        tools.iter().find(|t| t["name"] == "get_system").unwrap()["annotations"]["readOnlyHint"]
            == true
    );
    let first = client.call("search_bodies", args("Polonium", 0.0)).await?;
    ensure!(
        first["results"].as_array().unwrap().len() == 1 && first["coverage"]["status"] == "partial"
    );
    ensure!(
        first["hydration"]["status"] == "accepted",
        "admission failed: {}",
        first["hydration"]
    );
    let covered = client
        .call(
            "get_cache_coverage",
            json!({"system_address":"42","demand_id":first["hydration"]["demand_id"]}),
        )
        .await?;
    ensure!(
        covered["demand_status"]["status"] == "available"
            && covered["demand_status"]["demand_id"] == first["hydration"]["demand_id"]
    );
    ensure!(covered["demand_status"]["work_counts"].is_object());
    let plain_coverage = client
        .call("get_cache_coverage", json!({"system_address":"42"}))
        .await?;
    let mut without_status = covered.clone();
    without_status
        .as_object_mut()
        .unwrap()
        .remove("demand_status");
    // Source age is sampled at each call, so compare the retained states and
    // generation rather than interpreting elapsed wall time as a mutation.
    ensure!(without_status["catalog_generation"] == plain_coverage["catalog_generation"]);
    ensure!(plain_coverage.get("demand_status").is_none());
    let retry = client.call("search_bodies", args("polonium", -0.0)).await?;
    ensure!(
        retry["results"] == first["results"]
            && retry["hydration"]["status"] == "coalesced"
            && retry["hydration"]["demand_id"] == first["hydration"]["demand_id"]
    );
    ensure!(
        retry["hydration_suggestion"]["query_fingerprint"]
            == first["hydration_suggestion"]["query_fingerprint"],
        "equivalent normalized queries got different keys"
    );
    let limited = client.call("search_bodies", args("polonium", 0.0)).await?;
    ensure!(
        limited["hydration"]["status"] == "rate_limited" && limited["results"] == first["results"]
    );
    let budget = client
        .call("search_bodies", args("polonium", 200.0))
        .await?;
    ensure!(
        budget["hydration"]["status"] == "rejected_budget"
            && budget["hydration"]["reason"] == "radius_cap"
            && budget["results"] == first["results"]
    );
    let mut optout = args("polonium", 0.0);
    optout["request_hydration"] = json!(false);
    let pure = client.call("search_bodies", optout.clone()).await?;
    ensure!(pure["hydration"]["reason"] == "not_requested" && pure["results"] == first["results"]);
    client
        .call("get_system", json!({"system_address":"42"}))
        .await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_cache.demand")
        .fetch_one(&mut admin)
        .await?;
    let scope: String = sqlx::query_scalar("SELECT principal_id FROM edda_cache.demand")
        .fetch_one(&mut admin)
        .await?;
    ensure!(
        count == 1 && scope == "server-bound-principal",
        "MCP caller changed scope or duplicated durable intent"
    );
    // Transport outage and a wrong independent credential degrade only receipt.
    let wrong = TemporaryToken::new("synthetic-mcp-incorrect-demand-token")?;
    let mut wrong_client = mcp(&api, &wrong, database.name(), &reader_login, &base).await?;
    let denied = wrong_client
        .call("search_bodies", args("polonium", 0.0))
        .await?;
    ensure!(
        denied["results"] == first["results"] && denied["hydration"]["status"] == "unavailable"
    );
    let denied_status = wrong_client
        .call(
            "get_cache_coverage",
            json!({"system_address":"42","demand_id":first["hydration"]["demand_id"]}),
        )
        .await?;
    ensure!(
        denied_status["catalog_generation"] == plain_coverage["catalog_generation"]
            && denied_status["demand_status"]["status"] == "unavailable"
    );
    wrong_client.close().await?;
    drop(server);
    let offline = client.call("search_bodies", args("polonium", 0.0)).await?;
    ensure!(
        offline["results"] == first["results"] && offline["hydration"]["status"] == "unavailable"
    );
    let offline_status = client
        .call(
            "get_cache_coverage",
            json!({"system_address":"42","demand_id":first["hydration"]["demand_id"]}),
        )
        .await?;
    ensure!(
        offline_status["catalog_generation"] == plain_coverage["catalog_generation"]
            && offline_status["demand_status"]["status"] == "unavailable"
    );
    client.close().await?;
    // A held response verifies the one-second sub-budget and cancellation while
    // the synchronous result is already available. No background retry occurs.
    let seen = Arc::new(AtomicUsize::new(0));
    let notified = Arc::new(tokio::sync::Notify::new());
    let (counter, signal) = (seen.clone(), notified.clone());
    let status_seen = Arc::new(AtomicUsize::new(0));
    let status_counter = status_seen.clone();
    let slow = axum::Router::new()
        .route(
            "/internal/v1/hydration-demands",
            axum::routing::post(move || {
                let (counter, signal) = (counter.clone(), signal.clone());
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    signal.notify_one();
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    axum::Json(json!({"status":"unavailable"}))
                }
            }),
        )
        .route(
            "/internal/v1/hydration-demands/{id}",
            axum::routing::get(move || {
                let counter = status_counter.clone();
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    axum::Json(json!({"status":"unavailable"}))
                }
            }),
        );
    let (slow_base, _slow_server) = serve(slow).await?;
    let mut slow_client = mcp(&api, &demand, database.name(), &reader_login, &slow_base).await?;
    let started = Instant::now();
    let timeout = slow_client
        .call("search_bodies", args("polonium", 0.0))
        .await?;
    ensure!(
        started.elapsed() < Duration::from_secs(3)
            && seen.load(Ordering::SeqCst) == 1
            && timeout["results"] == first["results"]
            && timeout["hydration"]["status"] == "unavailable",
        "demand timeout lost successful query or retried"
    );
    notified.notified().await;
    let started = Instant::now();
    let held_status = slow_client
        .call(
            "get_cache_coverage",
            json!({"system_address":"42","demand_id":first["hydration"]["demand_id"]}),
        )
        .await?;
    ensure!(
        started.elapsed() < Duration::from_secs(3)
            && status_seen.load(Ordering::SeqCst) == 1
            && held_status["catalog_generation"] == plain_coverage["catalog_generation"]
            && held_status["demand_status"]["status"] == "unavailable",
        "status timeout lost retained coverage or retried"
    );
    slow_client.send(json!({"jsonrpc":"2.0","id":900,"method":"tools/call","params":{"name":"search_bodies","arguments":args("polonium",0.0)}})).await?;
    tokio::time::timeout(Duration::from_secs(3), notified.notified()).await?;
    slow_client.send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":900,"reason":"isolated test cancellation"}})).await?;
    let after_cancel = slow_client.call("search_bodies", optout).await?;
    ensure!(
        after_cancel["results"] == first["results"] && seen.load(Ordering::SeqCst) == 2,
        "cancelled request retried or blocked subsequent query"
    );
    // Two pending post-query calls consume both bridge permits. A third tool
    // must fail quickly rather than enqueue more HTTP work or open more SQL.
    for id in [901, 902] {
        slow_client.send(json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"search_bodies","arguments":args("polonium",0.0)}})).await?;
        tokio::time::timeout(Duration::from_secs(3), notified.notified()).await?;
    }
    let full = slow_client
        .request(
            "tools/call",
            json!({"name":"get_system","arguments":{"system_address":"42"}}),
        )
        .await?;
    ensure!(
        full["isError"] == true && seen.load(Ordering::SeqCst) == 4,
        "pending demand calls escaped bridge concurrency bound"
    );
    for id in [901, 902] {
        slow_client.send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id,"reason":"isolated slot cancellation"}})).await?;
    }
    slow_client.close().await?;
    // Admission never writes public identities/coordinates or changes generation.
    ensure!(edda_catalog::catalog_generation(&mut admin).await? == 1);
    pool.close().await;
    Ok(())
}
