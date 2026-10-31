mod common;
use anyhow::{Result, ensure};
use common::{Extract, body, counts};
use edda_catalog::{
    catalog_generation, load_extract, migrate,
    read::{SystemSelector, read_body, read_system, resolve_system},
};
use edda_domain::{GameBodyId, SystemAddress};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::Row;

fn system(
    address: Option<u64>,
    provider_id: &str,
    name: &str,
    x: Option<f64>,
    date: &str,
    body_id: Option<u64>,
    body_provider: &str,
) -> Value {
    let mut b = body(
        body_id.unwrap_or(1),
        &format!("{name} 1"),
        json!([]),
        json!({"polonium":1.25}),
    );
    b["game_body_id"] = json!(body_id);
    b["provider_id"] = json!(body_provider);
    b["observed_at"] = json!(date);
    json!({"system_address":address.map(|v|v.to_string()),"provider_id":provider_id,"name":name,"position_ly":x.map(|x|json!({"x":x,"y":0,"z":0})),"bodies":[b],"observed_at":date,"provider":"edsm"})
}
fn address(id: u64) -> SystemSelector {
    SystemSelector::Address {
        system_address: SystemAddress::new(id),
    }
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL identity/coordinate/read-port proof"]
async fn exact_alias_quarantine_resolution_ambiguity_and_coordinate_audit() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    migrate(&mut db).await?;
    let pending = Extract::from_system(
        system(
            None,
            "77",
            "Earlier Name",
            Some(1.0),
            "2020-01-01T00:00:00Z",
            None,
            "501",
        ),
        "pending-source",
    )?;
    let result = load_extract(&mut db, &pending.0).await?;
    ensure!(
        result["unresolved_systems"] == 1,
        "provider-only system was guessed instead of quarantined"
    );
    let selector = SystemSelector::Provider {
        provider: "edsm".into(),
        external_key: "id:77".into(),
    };
    ensure!(
        resolve_system(&mut db, &selector, 20).await?["status"] == "unresolved",
        "pending provider identity not visible as unresolved"
    );
    let first = Extract::from_system(
        system(
            Some(42),
            "77",
            "Newer Name",
            Some(2.0),
            "2021-01-01T00:00:00Z",
            Some(1),
            "501",
        ),
        "known-source",
    )?;
    let known = load_extract(&mut db, &first.0).await?;
    ensure!(
        resolve_system(&mut db, &selector, 20).await?["alternatives"][0]["system_address"] == "42",
        "exact provider alias not registered"
    );
    edda_catalog::reconcile_extract(&mut db, &pending.0).await?;
    let unresolved:i64=sqlx::query_scalar("SELECT count(*) FROM edda_catalog.unresolved_public_entity WHERE resolved_system_id IS NULL").fetch_one(&mut db).await?;
    ensure!(
        unresolved == 0,
        "known aliases failed explicit reconciliation"
    );
    let earlier = resolve_system(
        &mut db,
        &SystemSelector::Name {
            name: "earlier name".into(),
        },
        20,
    )
    .await?;
    ensure!(
        earlier["status"] == "resolved" && earlier["alternatives"][0]["name"] == "Newer Name",
        "historical name alias or deterministic name projection missing"
    );
    let body = read_body(&mut db, &address(42), GameBodyId(1)).await?;
    ensure!(
        body["body"]["materials"][0]["key"] == "polonium"
            && body["body"]["attributes"]["landable"] == true,
        "public body read omitted evidence"
    );
    let second = Extract::from_system(
        system(
            Some(43),
            "78",
            "Newer Name",
            Some(3.0),
            "2022-01-01T00:00:00Z",
            Some(1),
            "601",
        ),
        "ambiguous-name",
    )?;
    load_extract(&mut db, &second.0).await?;
    let ambiguous = read_system(
        &mut db,
        &SystemSelector::Name {
            name: "Newer Name".into(),
        },
        1,
    )
    .await?;
    ensure!(
        ambiguous["status"] == "ambiguous"
            && ambiguous["has_more"] == true
            && ambiguous.get("bodies").is_none(),
        "ambiguous name silently selected first match"
    );
    let before = counts(&mut db).await?;
    let conflicting = Extract::from_system(
        system(
            Some(99),
            "77",
            "Wrong Identity",
            Some(9.0),
            "2023-01-01T00:00:00Z",
            Some(1),
            "901",
        ),
        "provider-conflict",
    )?;
    ensure!(
        load_extract(&mut db, &conflicting.0).await.is_err() && counts(&mut db).await? == before,
        "provider ID rebound to a different game identity"
    );
    let generation = catalog_generation(&mut db).await?;
    let selected = edda_catalog::select_position(
        &mut db,
        SystemAddress::new(42),
        known["artifact_key"].as_str().unwrap(),
        generation,
        "verified public source preference",
    )
    .await?;
    let newer = Extract::from_system(
        system(
            Some(42),
            "77",
            "Latest Name",
            Some(4.0),
            "2024-01-01T00:00:00Z",
            Some(1),
            "501",
        ),
        "later-public-source",
    )?;
    load_extract(&mut db, &newer.0).await?;
    let current = read_system(&mut db, &address(42), 20).await?;
    ensure!(
        current["alternatives"][0]["position_ly"]["x"] == 2.0
            && current["position_evidence"]["operator_override"] == true
            && current["position_evidence"]["conflicting_source_coordinates"] == true,
        "operator selection lost or conflicting evidence hidden"
    );
    ensure!(
        edda_catalog::select_position(
            &mut db,
            SystemAddress::new(42),
            known["artifact_key"].as_str().unwrap(),
            selected["catalog_generation"].as_i64().unwrap(),
            "stale"
        )
        .await
        .is_err(),
        "stale coordinate mutation accepted"
    );
    let generation = catalog_generation(&mut db).await?;
    edda_catalog::resume_position_selection(&mut db, SystemAddress::new(42), generation).await?;
    let current = read_system(&mut db, &address(42), 20).await?;
    ensure!(
        current["alternatives"][0]["position_ly"]["x"] == 4.0
            && current["position_evidence"]["operator_override"] == false,
        "resuming deterministic public policy failed"
    );
    let audits=sqlx::query("SELECT old_position,new_position,actor FROM edda_catalog.position_correction_audit WHERE system_id=(SELECT id FROM edda_catalog.system_catalog WHERE system_address=42)").fetch_all(&mut db).await?;
    ensure!(
        audits.len() >= 3
            && audits
                .iter()
                .all(|r| !r.get::<String, _>("actor").is_empty()),
        "coordinate audit trail missing"
    );
    let unlocated = Extract::from_system(
        system(
            Some(44),
            "79",
            "No Public Position",
            None,
            "2020-01-01T00:00:00Z",
            Some(1),
            "701",
        ),
        "unlocated-source",
    )?;
    load_extract(&mut db, &unlocated.0).await?;
    let found = read_system(&mut db, &address(44), 20).await?;
    ensure!(
        found["status"] == "resolved" && found["alternatives"][0]["position_ly"].is_null(),
        "missing public coordinates became zero or lost identity"
    );
    println!(
        "Verified exact alias resolution, quarantine/reconciliation, name ambiguity, unlocated identity and audited/fenced public coordinate selection."
    );
    Ok(())
}

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL deterministic reconciliation proof"]
async fn source_order_does_not_change_projection_and_mixed_cycles_fail() -> Result<()> {
    let old = Extract::from_system(
        system(
            Some(42),
            "77",
            "Old",
            Some(-1.0),
            "2020-01-01T00:00:00Z",
            Some(1),
            "501",
        ),
        "old",
    )?;
    let new = Extract::from_system(
        system(
            Some(42),
            "77",
            "New",
            Some(2.0),
            "2021-01-01T00:00:00Z",
            Some(1),
            "501",
        ),
        "new",
    )?;
    for order in [[&old, &new], [&new, &old]] {
        let database = TestDatabase::create().await?;
        let mut db = database.connect().await?;
        migrate(&mut db).await?;
        for input in order {
            load_extract(&mut db, &input.0).await?;
        }
        let current = read_system(&mut db, &address(42), 20).await?;
        ensure!(
            current["alternatives"][0]["name"] == "New"
                && current["alternatives"][0]["position_ly"]["x"] == 2.0,
            "import order changed public projection"
        );
        let mut base = system(
            Some(42),
            "77",
            "Tree",
            Some(2.0),
            "2022-01-01T00:00:00Z",
            Some(1),
            "501",
        );
        let mut b1 = body(1, "Tree 1", json!([]), json!({}));
        b1["observed_at"] = json!("2022-01-01T00:00:00Z");
        let mut b2 = body(2, "Tree 2", json!([{"Planet":1}]), json!({}));
        b2["observed_at"] = json!("2022-01-01T00:00:00Z");
        base["bodies"] = json!([b1, b2]);
        load_extract(&mut db, &Extract::from_system(base.clone(), "base-tree")?.0).await?;
        let mut cycle = body(1, "Tree 1", json!([{"Planet":2}]), json!({}));
        cycle["observed_at"] = json!("2023-01-01T00:00:00Z");
        base["bodies"] = json!([cycle]);
        let before = counts(&mut db).await?;
        ensure!(
            load_extract(&mut db, &Extract::from_system(base, "mixed-cycle")?.0)
                .await
                .is_err()
                && counts(&mut db).await? == before,
            "cycle spanning selected source observations was accepted"
        );
    }
    Ok(())
}
