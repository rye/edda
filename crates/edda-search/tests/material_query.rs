#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
use anyhow::{Result, ensure};
use common::{Extract, body};
use edda_domain::PositionLy;
use edda_search::{MaterialFilters, MaterialQuery, search_material_query};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};

fn body_with(
    id: u64,
    percent: Option<f64>,
    landable: Value,
    temperature: Value,
    arrival: Value,
) -> Value {
    let mut b = body(
        id,
        &format!("Body {id}"),
        json!([]),
        percent.map_or(Value::Null, |p| json!({"polonium":p})),
    );
    b["landable"] = landable;
    b["surface_temperature_k"] = temperature;
    b["arrival_distance_ls"] = arrival;
    b
}
fn system(address: u64, x: f64, y: f64, bodies: Value) -> Value {
    json!({"system_address":address.to_string(),"name":format!("Public {address}"),"position_ly":{"x":x,"y":y,"z":0},"bodies":bodies,"observed_at":null,"provider":"edsm"})
}
fn query() -> MaterialQuery {
    MaterialQuery::new(
        PositionLy {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        5.0,
        "polonium",
        100,
    )
}
fn identities(value: &Value) -> Vec<String> {
    value["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            format!(
                "{}:{}",
                v["system_address"].as_str().unwrap(),
                v["game_body_id"]
            )
        })
        .collect()
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL bounded query filters, exact sphere and generation-fenced pagination proof"]
async fn filters_unknowns_exact_radius_and_keyset_pages_share_a_catalog_snapshot() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_catalog::migrate(&mut db).await?;
    let fixture = Extract::from_systems(
        &[
            system(
                42,
                0.0,
                0.0,
                json!([
                    body_with(1, Some(1.0), json!(true), json!(100), json!(1)),
                    body_with(2, Some(1.0), json!(true), json!(100), json!(2)),
                    body_with(3, Some(2.0), json!(true), json!(200), json!(1)),
                    body_with(4, Some(3.0), json!(false), json!(100), json!(1)),
                    body_with(5, Some(4.0), Value::Null, json!(100), json!(1)),
                    body_with(6, None, json!(true), json!(100), json!(1)),
                    body_with(7, Some(0.3), json!(true), Value::Null, Value::Null)
                ]),
            ),
            system(
                43,
                0.0,
                0.0,
                json!([body_with(1, Some(1.0), json!(true), json!(100), json!(1))]),
            ),
            system(
                44,
                -3.0,
                4.0,
                json!([body_with(1, Some(10.0), json!(true), json!(100), json!(1))]),
            ),
            system(
                u64::MAX,
                0.0,
                0.0,
                json!([body_with(1, Some(1.0), json!(true), json!(100), json!(1))]),
            ),
            // Inside the bounding cube but outside the exact sphere.
            system(
                45,
                4.0,
                4.0,
                json!([body_with(1, Some(99.0), json!(true), json!(100), json!(1))]),
            ),
            system(
                46,
                6.0,
                0.0,
                json!([body_with(1, Some(99.0), json!(true), json!(100), json!(1))]),
            ),
        ],
        "material-query-filter-source",
    )?;
    edda_catalog::load_extract(&mut db, &fixture.0).await?;
    let expected = vec![
        "42:3",
        "42:1",
        "42:2",
        "43:1",
        "18446744073709551615:1",
        "42:7",
        "44:1",
    ];
    let base = search_material_query(&mut db, &query(), true).await?;
    ensure!(
        identities(&base) == expected && base["has_more"] == false && base["next_cursor"].is_null()
    );
    ensure!(base["results"][6]["distance_ly"] == 5.0 && base["coverage"]["status"] == "partial");
    ensure!(
        !base["query_plan"].is_null(),
        "fixed-query explanation missing"
    );
    let mut filtered = query();
    filtered.filters = MaterialFilters {
        min_material_percent: Some(1.0),
        min_temperature_k: Some(90.0),
        max_temperature_k: Some(110.0),
        min_arrival_distance_ls: Some(0.5),
        max_arrival_distance_ls: Some(1.5),
        ..Default::default()
    };
    let result = search_material_query(&mut db, &filtered, false).await?;
    ensure!(
        identities(&result) == vec!["42:1", "43:1", "18446744073709551615:1", "44:1"],
        "numeric inclusive bounds were not applied"
    );
    ensure!(
        result["hydration_suggestion"]["query_fingerprint"]
            != base["hydration_suggestion"]["query_fingerprint"],
        "different filters share intent fingerprint"
    );
    filtered.filters = MaterialFilters {
        landable: Some(false),
        ..Default::default()
    };
    let result = search_material_query(&mut db, &filtered, false).await?;
    ensure!(identities(&result) == vec!["42:4"] && result["results"][0]["landable"] == false);
    filtered.filters.landable = None;
    let result = search_material_query(&mut db, &filtered, false).await?;
    ensure!(
        result["results"].as_array().unwrap().len() == 9
            && result["results"][0]["landable"].is_null(),
        "unknown landability became known or was dropped from any filter"
    );
    filtered.filters = MaterialFilters {
        min_temperature_k: Some(0.0),
        ..Default::default()
    };
    let result = search_material_query(&mut db, &filtered, false).await?;
    ensure!(
        !identities(&result).contains(&"42:7".into()),
        "unknown temperature matched a numeric bound"
    );

    let mut page_query = query();
    page_query.limit = 2;
    let mut got = Vec::new();
    let mut first_cursor = None;
    let mut fingerprint = None;
    for page in 0..4 {
        let value = search_material_query(&mut db, &page_query, false).await?;
        got.extend(identities(&value));
        if page == 0 {
            first_cursor = value["next_cursor"].as_str().map(str::to_owned);
            fingerprint = Some(value["hydration_suggestion"]["query_fingerprint"].clone());
        }
        ensure!(
            Some(value["hydration_suggestion"]["query_fingerprint"].clone()) == fingerprint,
            "pagination generated independent hydration intent"
        );
        if !value["has_more"].as_bool().unwrap() {
            ensure!(value["next_cursor"].is_null());
            break;
        }
        page_query.cursor = value["next_cursor"].as_str().map(str::to_owned);
        // Case and signed zero are semantically equivalent across pages.
        page_query.material = "POLONIUM".into();
        page_query.center.x = -0.0;
    }
    ensure!(
        got == expected,
        "keyset pages skipped or repeated tied bodies: {got:?}"
    );
    let mut invalid = page_query.clone();
    invalid.cursor = first_cursor.clone();
    invalid.center.x = 1.0;
    ensure!(
        search_material_query(&mut db, &invalid, false)
            .await
            .unwrap_err()
            .to_string()
            .contains("cursor_query_mismatch")
    );
    invalid = page_query.clone();
    invalid.cursor = first_cursor.clone();
    invalid.filters.min_material_percent = Some(0.1);
    ensure!(
        search_material_query(&mut db, &invalid, false)
            .await
            .is_err()
    );
    invalid = page_query.clone();
    invalid.cursor = first_cursor.clone();
    invalid.limit = 3;
    ensure!(
        search_material_query(&mut db, &invalid, false)
            .await
            .is_err()
    );
    for cursor in [
        "malformed".into(),
        "edda1.1".into(),
        "edda1.ff".into(),
        "x".repeat(2049),
    ] {
        invalid = page_query.clone();
        invalid.cursor = Some(cursor);
        ensure!(
            search_material_query(&mut db, &invalid, false)
                .await
                .is_err()
        );
    }
    // A public catalog change invalidates the continuation even when outside
    // this sphere; no cross-import snapshot stability is implied.
    let changed = Extract::from_system(
        system(47, 100.0, 0.0, json!([])),
        "material-query-later-source",
    )?;
    edda_catalog::load_extract(&mut db, &changed.0).await?;
    page_query.cursor = first_cursor;
    ensure!(
        search_material_query(&mut db, &page_query, false)
            .await
            .unwrap_err()
            .to_string()
            .contains("cursor_stale")
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL argument rejection before material reads"]
async fn malformed_bounds_never_become_unknown_or_unbounded_filters() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    // No schema installed: every malformed argument must be rejected first.
    let mut invalid = query();
    invalid.filters.min_material_percent = Some(101.0);
    ensure!(
        search_material_query(&mut db, &invalid, false)
            .await
            .unwrap_err()
            .to_string()
            .contains("percentage")
    );
    for (lo, hi) in [
        (Some(-1.0), None),
        (None, Some(f64::INFINITY)),
        (Some(100.0), Some(99.0)),
    ] {
        invalid = query();
        invalid.filters.min_temperature_k = lo;
        invalid.filters.max_temperature_k = hi;
        ensure!(
            search_material_query(&mut db, &invalid, false)
                .await
                .unwrap_err()
                .to_string()
                .contains("temperature")
        );
        invalid = query();
        invalid.filters.min_arrival_distance_ls = lo;
        invalid.filters.max_arrival_distance_ls = hi;
        ensure!(
            search_material_query(&mut db, &invalid, false)
                .await
                .unwrap_err()
                .to_string()
                .contains("arrival")
        );
    }
    invalid = query();
    invalid.filters.min_material_percent = Some(f64::NAN);
    ensure!(
        search_material_query(&mut db, &invalid, false)
            .await
            .unwrap_err()
            .to_string()
            .contains("percentage")
    );
    invalid = query();
    invalid.material = "p".repeat(65);
    ensure!(
        search_material_query(&mut db, &invalid, false)
            .await
            .unwrap_err()
            .to_string()
            .contains("material key")
    );
    Ok(())
}
