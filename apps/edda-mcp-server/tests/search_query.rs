//! Actual MCP schema/defaults and generation-fenced query continuation.
#[path = "../../../crates/edda-catalog/tests/common/mod.rs"]
mod common;
mod support;
use anyhow::{Result, ensure};
use edda_domain::PositionLy;
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use support::{Client, TemporaryToken};

fn args() -> Value {
    json!({"material":"polonium","radius_ly":0,"limit":1,"center_ly":{"x":0,"y":0,"z":0}})
}
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL and actual MCP filter/schema/pagination proof"]
async fn material_query_schema_defaults_filters_and_stale_cursor_are_honest() -> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let login = format!("{}_reader_login", database.name());
    let mut cleanup = roles.names();
    cleanup.push(login.clone());
    database.register_role_cleanup(cleanup)?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    let bodies = (1..=3)
        .map(|id| {
            let mut body = common::body(
                id,
                &format!("Public {id}"),
                json!([]),
                json!({"polonium":id}),
            );
            body["landable"] = json!(id != 3);
            body["surface_temperature_k"] = json!(id * 100);
            body["arrival_distance_ls"] = json!(id);
            body
        })
        .collect::<Vec<_>>();
    let fixture = common::Extract::for_system(
        42,
        "Public",
        PositionLy {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        json!(bodies),
        "mcp-query-filter-source",
    )?;
    edda_catalog::load_extract(&mut db, &fixture.0).await?;
    edda_runtime::configure_roles(&mut db, &roles).await?;
    edda_runtime::authorize_login(&mut db, &login, "reader").await?;
    let token = TemporaryToken::new("synthetic-mcp-query-filter-credential")?;
    let mut client = Client::start(&token.0, database.name(), &login, &[]).await?;
    let tools = client.request("tools/list", json!({})).await?;
    let search = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "search_bodies")
        .unwrap();
    for field in [
        "min_material_percent",
        "landable",
        "min_temperature_k",
        "max_temperature_k",
        "min_arrival_distance_ls",
        "max_arrival_distance_ls",
        "cursor",
    ] {
        ensure!(
            !search["inputSchema"]["properties"][field].is_null(),
            "MCP omitted {field} schema"
        );
    }
    let first = client.call("search_bodies", args()).await?;
    ensure!(
        first["results"][0]["game_body_id"] == 2
            && first["filters"]["landable"] == true
            && first["has_more"] == true,
        "default landability or ordering changed"
    );
    let mut next = args();
    next["cursor"] = first["next_cursor"].clone();
    let second = client.call("search_bodies", next.clone()).await?;
    ensure!(
        second["results"][0]["game_body_id"] == 1
            && second["next_cursor"].is_null()
            && second["hydration_suggestion"]["query_fingerprint"]
                == first["hydration_suggestion"]["query_fingerprint"]
    );
    let mut filtered = args();
    filtered["max_temperature_k"] = json!(150);
    filtered["min_material_percent"] = json!(0.5);
    filtered["min_arrival_distance_ls"] = json!(1);
    filtered["max_arrival_distance_ls"] = json!(1);
    ensure!(client.call("search_bodies", filtered).await?["results"][0]["game_body_id"] == 1);
    let mut any = args();
    any["landable"] = Value::Null;
    ensure!(
        client.call("search_bodies", any.clone()).await?["results"][0]["game_body_id"] == 3,
        "explicit any landability was treated as default true"
    );
    any["landable"] = json!(false);
    ensure!(client.call("search_bodies", any).await?["results"][0]["landable"] == false);
    let mut invalid = args();
    invalid["min_material_percent"] = json!(101);
    ensure!(
        client
            .request(
                "tools/call",
                json!({"name":"search_bodies","arguments":invalid})
            )
            .await?["isError"]
            == true
    );
    next["limit"] = json!(2);
    let changed = client
        .request(
            "tools/call",
            json!({"name":"search_bodies","arguments":next}),
        )
        .await?;
    ensure!(
        changed["isError"] == true
            && changed["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("cursor_query_mismatch")
    );
    let changed = common::Extract::for_system(
        43,
        "Later public",
        PositionLy {
            x: 100.0,
            y: 0.0,
            z: 0.0,
        },
        json!([]),
        "mcp-query-generation-change",
    )?;
    edda_catalog::load_extract(&mut db, &changed.0).await?;
    let mut stale = args();
    stale["cursor"] = first["next_cursor"].clone();
    let changed = client
        .request(
            "tools/call",
            json!({"name":"search_bodies","arguments":stale}),
        )
        .await?;
    ensure!(
        changed["isError"] == true
            && changed["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("cursor_stale"),
        "MCP hid the safe cursor restart reason"
    );
    client.close().await?;
    Ok(())
}
