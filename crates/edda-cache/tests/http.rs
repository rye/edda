#[path = "support/mod.rs"]
mod policy;
use anyhow::{Result, ensure};
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use edda_cache::{
    AuthScope,
    http::{self, DemandClient},
};
use edda_domain::CommanderId;
use edda_test_support::TestDatabase;
use tower::ServiceExt;

const TOKEN: &str = "synthetic-demand-credential-12345";
#[tokio::test]
async fn clients_reject_credential_urls_and_protected_network_downgrades() {
    assert!(DemandClient::new("http://example.test", TOKEN.into(), true).is_err());
    assert!(DemandClient::new("https://user:secret@example.test", TOKEN.into(), false).is_err());
    assert!(DemandClient::new("http://127.0.0.1:9", TOKEN.into(), false).is_err());
    let client = DemandClient::new("http://127.0.0.1:9", TOKEN.into(), true).unwrap();
    assert_eq!(
        client
            .submit(&policy::request(0.0, 0.0, "synthetic-key-0001"))
            .await
            .status,
        "unavailable"
    );
}
#[tokio::test]
#[ignore = "explicit disposable PostgreSQL HTTP authentication/scope/degraded-demand proof"]
async fn authenticated_demand_scope_is_server_bound_and_failure_is_a_receipt() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_cache::migrate(&mut db).await?;
    let _resources = resources::ResourceFixture::install(&mut db).await?;
    edda_cache::configure(&mut db, &policy::policy(), None).await?;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect_with(database.options())
        .await?;
    let scope = AuthScope::authenticated("mcp", CommanderId::new("synthetic")?)?;
    let router = http::router(pool.clone(), scope, TOKEN).await?;
    ensure!(
        router
            .clone()
            .oneshot(Request::get("/health/ready").body(Body::empty())?)
            .await?
            .status()
            == StatusCode::OK
    );
    let value = policy::request(0.0, 0.0, "synthetic-key-0001");
    let body = serde_json::to_vec(&value)?;
    let request = Request::post("/internal/v1/hydration-demands")
        .header("content-type", "application/json")
        .body(Body::from(body.clone()))?;
    ensure!(router.clone().oneshot(request).await?.status() == StatusCode::UNAUTHORIZED);
    let mut injection = serde_json::to_value(&value)?;
    injection["commander_id"] = serde_json::json!("other");
    let request = Request::post("/internal/v1/hydration-demands")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Body::from(serde_json::to_vec(&injection)?))?;
    ensure!(
        router.clone().oneshot(request).await?.status() == StatusCode::UNPROCESSABLE_ENTITY,
        "client selected another commander"
    );
    let request = Request::post("/internal/v1/hydration-demands")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Body::from(body.clone()))?;
    let response = router.clone().oneshot(request).await?;
    ensure!(response.status() == StatusCode::OK);
    let receipt: edda_cache::DemandReceipt =
        serde_json::from_slice(&to_bytes(response.into_body(), 16384).await?)?;
    ensure!(receipt.status == "accepted");
    sqlx::query("UPDATE edda_ingestion.resource_observation SET valid=false WHERE singleton")
        .execute(&mut db)
        .await?;
    ensure!(
        router
            .clone()
            .oneshot(Request::get("/health/ready").body(Body::empty())?)
            .await?
            .status()
            == StatusCode::SERVICE_UNAVAILABLE
    );
    ensure!(
        router
            .clone()
            .oneshot(Request::get("/health/live").body(Body::empty())?)
            .await?
            .status()
            == StatusCode::OK
    );
    edda_ingestion::observe_resources(&mut db).await?;
    ensure!(
        router
            .clone()
            .oneshot(Request::get("/health/ready").body(Body::empty())?)
            .await?
            .status()
            == StatusCode::OK
    );
    pool.close().await;
    let request = Request::post("/internal/v1/hydration-demands")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Body::from(body))?;
    let response = router.oneshot(request).await?;
    let receipt: edda_cache::DemandReceipt =
        serde_json::from_slice(&to_bytes(response.into_body(), 16384).await?)?;
    ensure!(
        receipt.status == "unavailable" && receipt.reason == "demand_store_unavailable",
        "store failure lost typed degraded receipt"
    );
    Ok(())
}
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
