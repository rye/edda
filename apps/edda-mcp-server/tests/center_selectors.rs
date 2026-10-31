#[path = "../../../crates/edda-catalog/tests/common/mod.rs"]
mod common;
mod support;
use anyhow::{Result, ensure};
use edda_domain::PositionLy;
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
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
    let address = format!("http://{}", listener.local_addr()?);
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((address, Server(task)))
}
fn system(address: u64, name: &str, position: Value, bodies: Value) -> Value {
    json!({"system_address":address.to_string(),"name":name,"position_ly":position,"bodies":bodies,"observed_at":null,"provider":"edsm"})
}
fn args() -> Value {
    json!({"material":"polonium","radius_ly":0,"limit":1,"center_system_address":"42"})
}

#[tokio::test]
#[ignore = "disposable SQL and actual MCP public address/name center selectors, ambiguity, cursor and private/demand isolation"]
async fn public_center_selectors_override_private_context_and_never_guess_or_submit_unresolved()
-> Result<()> {
    let mut database = TestDatabase::create().await?;
    let roles = edda_runtime::RoleSet::with_prefix(database.name());
    let login = format!("{}_reader_login", database.name());
    let mut cleanup = roles.names();
    cleanup.push(login.clone());
    database.register_role_cleanup(cleanup)?;
    let mut db = database.connect().await?;
    edda_runtime::migrate(&mut db).await?;
    let bodies = json!([
        common::body(1, "Center1", json!([]), json!({"polonium":1})),
        common::body(2, "Center2", json!([]), json!({"polonium":2})),
        common::body(3, "Center3", json!([]), json!({"polonium":3}))
    ]);
    let mut systems = vec![
        system(
            42,
            "Public Center",
            json!({"x":0,"y":0,"z":0}),
            bodies.clone(),
        ),
        system(
            u64::MAX,
            "Unsigned Center",
            json!({"x":100,"y":0,"z":0}),
            json!([common::body(
                1,
                "Unsigned1",
                json!([]),
                json!({"polonium":5})
            )]),
        ),
        system(45, "Unlocated Center", Value::Null, json!([])),
    ];
    // More than20 exact name matches prove bounded alternatives plus truncation.
    for address in 100..121 {
        systems.push(system(
            address,
            "Ambiguous",
            json!({"x":address,"y":0,"z":0}),
            json!([]),
        ));
    }
    let mut unresolved = system(0, "Pending Public", json!({"x":0,"y":0,"z":0}), json!([]));
    unresolved["system_address"] = Value::Null;
    unresolved["provider_id"] = json!("777");
    systems.push(unresolved);
    let fixture = common::Extract::from_systems(&systems, "public-center-selector-source")?;
    edda_catalog::load_extract(&mut db, &fixture.0).await?;
    let alias = common::Extract::for_system(
        42,
        "Former Public Center",
        PositionLy {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        bodies,
        "public-center-alias-source",
    )?;
    edda_catalog::load_extract(&mut db, &alias.0).await?;
    edda_runtime::configure_roles(&mut db, &roles).await?;
    edda_runtime::authorize_login(&mut db, &login, "reader").await?;
    let private_calls = Arc::new(AtomicUsize::new(0));
    let calls = private_calls.clone();
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let (private_url,private_server)=serve(axum::Router::new().route("/v1/commander/context",axum::routing::get(move||{let calls=calls.clone();async move{calls.fetch_add(1,Ordering::SeqCst);axum::Json(json!({"confirmed_location":{"system_name":"Private Old Center","system_address":"999","star_pos_ly":[999,0,0],"observed_at":"2001-01-01T00:00:00Z","received_at_unix":now,"sequence":42,"private_chat":"DO_NOT_LEAK"},"transport_gap":false,"private_chat":"DO_NOT_LEAK"}))}}))).await?;
    let demands = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured = demands.clone();
    let (demand_url,_demand_server)=serve(axum::Router::new().route("/internal/v1/hydration-demands",axum::routing::post(move|axum::Json(body):axum::Json<Value>|{let captured=captured.clone();async move{captured.lock().unwrap().push(body);axum::Json(json!({"status":"accepted","demand_id":"00000000-0000-0000-0000-000000000001","expires_at":"2099-01-01T00:00:00Z","reason":"synthetic_accepted","phase":"queued","admitted_systems":1}))}}))).await?;
    let token = TemporaryToken::new("synthetic-private-reader-token")?;
    let demand_token = TemporaryToken::new("synthetic-independent-demand-token")?;
    let extra = [
        "--demand-server",
        demand_url.as_str(),
        "--demand-token-file",
        demand_token.0.to_str().unwrap(),
        "--allow-demand-loopback-http",
    ];
    let mut client = Client::start_at(
        &token.0,
        &private_url,
        Some((database.name(), &login)),
        &extra,
    )
    .await?;
    let discovery = client.request("tools/list", json!({})).await?;
    let schema = &discovery["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "search_bodies")
        .unwrap()["inputSchema"]["properties"];
    ensure!(
        schema["center_system_address"]["maxLength"] == 20
            && schema["center_system_name"]["maxLength"] == 512
    );
    let first = client.call("search_bodies", args()).await?;
    ensure!(
        first["query_executed"] == true
            && first["center_context"]["kind"] == "public_system"
            && first["center_context"]["system_address"] == "42"
            && first["results"][0]["game_body_id"] == 3
            && first["hydration"]["status"] == "accepted"
    );
    ensure!(private_calls.load(Ordering::SeqCst) == 0 && demands.lock().unwrap().len() == 1);
    ensure!(demands.lock().unwrap()[0]["center"] == json!({"x":0.0,"y":0.0,"z":0.0}));
    let mut named = args();
    named
        .as_object_mut()
        .unwrap()
        .remove("center_system_address");
    named["center_system_name"] = json!("fOrMeR pUbLiC cEnTeR");
    named["cursor"] = first["next_cursor"].clone();
    named["request_hydration"] = json!(false);
    let second = client.call("search_bodies", named.clone()).await?;
    ensure!(
        second["results"][0]["game_body_id"] == 2
            && second["center_ly"] == first["center_ly"]
            && second["hydration_suggestion"]["query_fingerprint"]
                == first["hydration_suggestion"]["query_fingerprint"]
    );
    let mut unsigned = args();
    unsigned["center_system_address"] = json!("18446744073709551615");
    unsigned["request_hydration"] = json!(false);
    let far = client.call("search_bodies", unsigned.clone()).await?;
    ensure!(
        far["center_context"]["system_address"] == "18446744073709551615"
            && far["results"][0]["system_address"] == "18446744073709551615"
            && far["results"][0]["distance_ly"] == 0.0
    );
    let before = demands.lock().unwrap().len();
    for (key, value, status, reason) in [
        (
            "center_system_name",
            "Ambiguous",
            "center_ambiguous",
            "ambiguous_public_system",
        ),
        (
            "center_system_name",
            "Missing",
            "center_unavailable",
            "public_system_not_found",
        ),
        (
            "center_system_address",
            "45",
            "center_unavailable",
            "public_position_unknown",
        ),
        (
            "center_system_name",
            "Pending Public",
            "center_unavailable",
            "public_identity_unresolved",
        ),
    ] {
        let mut arguments = json!({"material":"polonium"});
        arguments[key] = json!(value);
        let value = client.call("search_bodies", arguments).await?;
        ensure!(
            value["status"] == status
                && value["query_executed"] == false
                && value["results"].is_null()
                && value["center_resolution"]["reason"] == reason
                && value["hydration"]["reason"] == "center_unresolved"
        );
        if status == "center_ambiguous" {
            ensure!(
                value["center_resolution"]["alternatives"]
                    .as_array()
                    .unwrap()
                    .len()
                    == 20
                    && value["center_resolution"]["has_more"] == true
            );
        }
    }
    for bad in [
        json!({"center_system_address":"42","center_system_name":"Public Center"}),
        json!({"center_system_address":"42","center_ly":{"x":0,"y":0,"z":0}}),
        json!({"center_system_address":"18446744073709551616"}),
        json!({"center_system_address":"-1"}),
        json!({"center_system_address":"42;DROP TABLE"}),
        json!({"center_system_name":"\nprivate"}),
        json!({"center_system_name":" "}),
        json!({"center_system_name":"x".repeat(513)}),
    ] {
        let mut bad = bad;
        bad["material"] = json!("polonium");
        let response = client
            .request(
                "tools/call",
                json!({"name":"search_bodies","arguments":bad}),
            )
            .await?;
        ensure!(response["isError"] == true);
    }
    ensure!(
        private_calls.load(Ordering::SeqCst) == 0 && demands.lock().unwrap().len() == before,
        "unresolved/invalid public center accessed private API or submitted intent"
    );
    // A changed resolved center cannot reuse a prior cursor.
    unsigned["cursor"] = first["next_cursor"].clone();
    let wrong = client
        .request(
            "tools/call",
            json!({"name":"search_bodies","arguments":unsigned}),
        )
        .await?;
    ensure!(wrong["isError"] == true && wrong.to_string().contains("cursor_query_mismatch"));
    // Implicit semantics still use the old confirmed event, with receipt age separate.
    let implicit = client
        .call(
            "search_bodies",
            json!({"material":"polonium","radius_ly":0,"request_hydration":false}),
        )
        .await?;
    ensure!(
        implicit["center_ly"]["x"] == 999.0
            && implicit["center_context"]["source_age_seconds"]
                .as_u64()
                .unwrap()
                > 1000000
            && implicit["center_context"]["receipt_age_seconds"]
                .as_u64()
                .unwrap()
                < 20
            && !implicit.to_string().contains("DO_NOT_LEAK")
    );
    ensure!(private_calls.load(Ordering::SeqCst) == 1);
    drop(private_server);
    ensure!(
        client.call("search_bodies", args()).await?["results"][0]["game_body_id"] == 3,
        "explicit public center depended on private API availability"
    );
    let changed = common::Extract::for_system(
        9999,
        "Later Public",
        PositionLy {
            x: 1000.0,
            y: 0.0,
            z: 0.0,
        },
        json!([]),
        "public-center-later",
    )?;
    edda_catalog::load_extract(&mut db, &changed.0).await?;
    named["cursor"] = first["next_cursor"].clone();
    let stale = client
        .request(
            "tools/call",
            json!({"name":"search_bodies","arguments":named}),
        )
        .await?;
    ensure!(stale["isError"] == true && stale.to_string().contains("cursor_stale"));
    client.close().await?;
    Ok(())
}
