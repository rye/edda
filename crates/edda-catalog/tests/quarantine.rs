mod common;
use anyhow::{Result, ensure};
use common::{Extract, body};
use edda_test_support::TestDatabase;
use serde_json::json;

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL scoped quarantine proof"]
async fn provider_only_bodies_do_not_merge_by_name_or_cross_system_scope() -> Result<()> {
    let database = TestDatabase::create().await?;
    let mut db = database.connect().await?;
    edda_catalog::migrate(&mut db).await?;
    let mut unknown = body(1, "Same Display Name", json!([]), json!({"polonium":1.25}));
    unknown["game_body_id"] = json!(null);
    unknown["provider_id"] = json!("777");
    let systems=(1..=2u64).map(|id|json!({"system_address":id.to_string(),"name":format!("System {id}"),"position_ly":{"x":id,"y":0,"z":0},"bodies":[unknown.clone()],"observed_at":null,"provider":"edsm"})).collect::<Vec<_>>();
    let input = Extract::from_systems(&systems, "two-scoped-unresolved-bodies")?;
    let loaded = edda_catalog::load_extract(&mut db, &input.0).await?;
    ensure!(
        loaded["unresolved_bodies"] == 2,
        "identical provider-only bodies in different systems collapsed"
    );
    let catalog_bodies: i64 = sqlx::query_scalar("SELECT count(*) FROM edda_catalog.body_catalog")
        .fetch_one(&mut db)
        .await?;
    ensure!(
        catalog_bodies == 0,
        "display names invented game body identity"
    );
    let mut known = systems[0].clone();
    known["bodies"][0]["game_body_id"] = json!(5);
    let evidence = Extract::from_system(known, "known-body-source")?;
    edda_catalog::load_extract(&mut db, &evidence.0).await?;
    edda_catalog::reconcile_extract(&mut db, &input.0).await?;
    let unresolved:i64=sqlx::query_scalar("SELECT count(*) FROM edda_catalog.unresolved_public_entity WHERE entity_kind='body' AND resolved_body_id IS NULL").fetch_one(&mut db).await?;
    ensure!(
        unresolved == 1,
        "one system's exact alias resolved a different system's body"
    );
    let output = edda_catalog::read::read_body(
        &mut db,
        &edda_catalog::read::SystemSelector::Address {
            system_address: edda_domain::SystemAddress::new(1),
        },
        edda_domain::GameBodyId(5),
    )
    .await?;
    ensure!(
        output["body"]["detail_status"] == "retained",
        "exact scoped alias did not restore body facts"
    );
    Ok(())
}
