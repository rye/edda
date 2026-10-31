#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "support/mod.rs"]
mod fixture;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
mod resources;
use anyhow::{Result, ensure};
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use edda_cache::{AuthScope, http::DemandClient};
use edda_cache_client::DemandStatus;
use edda_test_support::TestDatabase;
use serde_json::Value;
use tower::ServiceExt;

const TOKEN: &str = "synthetic-status-scope-one-credential";
const OTHER: &str = "synthetic-status-scope-two-credential";
struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn serve(router: Router) -> Result<(String, Server)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    Ok((
        base,
        Server(tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        })),
    ))
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL authenticated read-only demand progress proof"]
async fn status_is_principal_bound_readonly_and_available_while_admission_is_degraded() -> Result<()>
{
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_cache::migrate(&mut db).await?;
    let _resources = resources::ResourceFixture::install(&mut db).await?;
    let public = common::Extract::for_system(
        42,
        "Unhydrated public system",
        edda_domain::PositionLy {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        serde_json::Value::Null,
        "status-fixture",
    )?;
    edda_catalog::load_extract(&mut db, &public.0).await?;
    let policy = fixture::policy();
    edda_cache::configure(&mut db, &policy, None).await?;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect_with(database.options())
        .await?;
    let scope = AuthScope::authenticated("principal-one", policy.commander_id.clone())?;
    let other_scope = AuthScope::authenticated("principal-two", policy.commander_id.clone())?;
    let receipt = edda_cache::admit(
        &mut db,
        &scope,
        &fixture::request(0.0, 10.0, "status-test-key-0001"),
    )
    .await?;
    let id = receipt.demand_id.as_deref().unwrap();
    let app = edda_cache::http::router(pool.clone(), scope.clone(), TOKEN).await?;
    let other = edda_cache::http::router(pool.clone(), other_scope, OTHER).await?;
    let path = format!("/internal/v1/hydration-demands/{id}");
    let no_auth = app
        .clone()
        .oneshot(Request::get(&path).body(Body::empty())?)
        .await?;
    ensure!(no_auth.status() == StatusCode::UNAUTHORIZED);
    for injection in ["?principal_id=principal-two", "?commander_id=other"] {
        let result = app
            .clone()
            .oneshot(
                Request::get(format!("{path}{injection}"))
                    .header("authorization", format!("Bearer {TOKEN}"))
                    .body(Body::empty())?,
            )
            .await?;
        ensure!(
            result.status() == StatusCode::BAD_REQUEST,
            "status accepted client-selected scope"
        );
    }
    let invalid = app
        .clone()
        .oneshot(
            Request::get("/internal/v1/hydration-demands/not-a-uuid")
                .header("authorization", format!("Bearer {TOKEN}"))
                .body(Body::empty())?,
        )
        .await?;
    ensure!(invalid.status() == StatusCode::BAD_REQUEST);
    let (base, _server) = serve(app).await?;
    let (other_base, _other_server) = serve(other).await?;
    let own = DemandClient::new(&base, TOKEN.into(), true)?;
    let foreign = DemandClient::new(&other_base, OTHER.into(), true)?;
    let found = own.status(id).await;
    found.validate()?;
    ensure!(
        found.status == "available"
            && found.demand_id.as_deref() == Some(id)
            && found.phase.as_deref() == Some("waiting_for_source")
    );
    ensure!(found.admitted_systems == 1 && found.work_counts.get("waiting_for_source") == Some(&1));
    let hidden = foreign.status(id).await;
    let absent = foreign.status(&uuid::Uuid::new_v4().to_string()).await;
    ensure!(
        serde_json::to_value(hidden)? == serde_json::to_value(absent)?,
        "foreign receipt existence leaked"
    );
    let denied = DemandClient::new(&base, OTHER.into(), true)?
        .status(id)
        .await;
    ensure!(denied.status == "unavailable" && denied.demand_id.is_none());
    // Status never expires/refills/rechecks/adopts intent. It reports effective
    // expiry without repairing persisted state or consuming rate budget.
    sqlx::query("UPDATE edda_cache.demand SET expires_at=clock_timestamp()-interval '1 second'")
        .execute(&mut db)
        .await?;
    sqlx::query("UPDATE edda_ingestion.resource_observation SET valid=false WHERE singleton")
        .execute(&mut db)
        .await?;
    let before: Value = sqlx::query_scalar("SELECT jsonb_build_object('demand',(SELECT jsonb_agg(to_jsonb(d)) FROM edda_cache.demand d),'rate',(SELECT jsonb_agg(to_jsonb(r)) FROM edda_cache.principal_rate r))").fetch_one(&mut db).await?;
    let expired = own.status(id).await;
    ensure!(expired.status == "available" && expired.state.as_deref() == Some("expired"));
    let text = serde_json::to_string(&expired)?;
    for private in [
        "principal-one",
        "synthetic",
        "query_fingerprint",
        "source_root",
        "center",
        "request",
        "policy",
    ] {
        ensure!(
            !text.contains(private),
            "status leaked private operational content"
        );
    }
    let after: Value = sqlx::query_scalar("SELECT jsonb_build_object('demand',(SELECT jsonb_agg(to_jsonb(d)) FROM edda_cache.demand d),'rate',(SELECT jsonb_agg(to_jsonb(r)) FROM edda_cache.principal_rate r))").fetch_one(&mut db).await?;
    ensure!(before == after, "status mutated intent or rate state");
    pool.close().await;
    Ok(())
}

#[test]
fn bounded_status_dto_rejects_unknown_work_and_metadata_on_absent_receipts() -> Result<()> {
    let mut value = DemandStatus::not_found();
    value.validate()?;
    value.demand_id = Some(uuid::Uuid::new_v4().to_string());
    ensure!(value.validate().is_err());
    let mut value = DemandStatus::unavailable("demand_store_unavailable");
    value.work_counts.insert("private_source_path".into(), 1);
    ensure!(value.validate().is_err());
    Ok(())
}
