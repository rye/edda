#[path = "../../edda-catalog/tests/common/mod.rs"]
mod common;
#[path = "../../edda-ingestion/tests/common/resources.rs"]
#[allow(dead_code)]
mod resources;
#[path = "../../edda-catalog/tests/common/tier.rs"]
mod tier;
use anyhow::{Context, Result, ensure};
use edda_domain::{PositionLy, SystemAddress};
use edda_ingestion::{DetailTier, PreparedSource, Request};
use edda_test_support::TestDatabase;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

fn request(tier: DetailTier) -> Request {
    Request {
        systems: [SystemAddress::new(42)].into_iter().collect(),
        tier,
        priority: 50,
        reasons: ["strict-tier-proof".into()].into_iter().collect(),
        policy_version: "strict-tier-v1".into(),
        required_generation: 0,
        required_revision: 2,
        required_observed_after: None,
        retry_seconds: 60,
        max_attempts: 2,
        max_bytes: 1048576,
        max_bodies: 100,
    }
}
async fn proofs(db: &mut PgConnection) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_object_agg(artifact_key,normalized_body_sha256 ORDER BY artifact_key) FROM edda_catalog.body_observation").fetch_one(db).await?)
}
#[tokio::test]
#[ignore = "actual restricted importer/reader SQL pre-tier proof parity and wrapper tier selection, both orders"]
async fn restricted_importer_and_owner_compute_the_same_pre_tier_proofs() -> Result<()> {
    for composition in [Value::Null, json!({}), json!({"polonium":0.5})] {
        let first = tier::extract(0)?;
        let second = tier::extract(7)?;
        tier::edit_body(&first, |body| {
            body["material_percent"] = composition.clone()
        })?;
        tier::edit_body(&second, |body| {
            body["material_percent"] = composition.clone()
        })?;
        for reverse in [false, true] {
            let mut database = TestDatabase::create().await?;
            let mut admin = database.connect().await?;
            edda_runtime::migrate(&mut admin).await?;
            let _resources = resources::ResourceFixture::install(&mut admin).await?;
            let first_wins = tier::preflight_first_wins(&mut admin, &first, &second).await?;
            let (details, materials) = if first_wins {
                (&first, &second)
            } else {
                (&second, &first)
            };
            let mut tx = admin.begin().await?;
            tier::load_tier(&mut tx, &details.0, DetailTier::BodyDetails).await?;
            tier::load_tier(&mut tx, &materials.0, DetailTier::BodyMaterials).await?;
            let expected = proofs(&mut tx).await?;
            tx.rollback().await?;
            let roles = edda_runtime::RoleSet::with_prefix(database.name());
            let login = format!("{}_worker", database.name());
            let reader_login = format!("{}_query", database.name());
            let mut cleanup = roles.names();
            cleanup.extend([login.clone(), reader_login.clone()]);
            database.register_role_cleanup(cleanup)?;
            edda_runtime::configure_roles(&mut admin, &roles).await?;
            edda_runtime::authorize_login(&mut admin, &login, "importer").await?;
            edda_runtime::authorize_login(&mut admin, &reader_login, "reader").await?;
            let mut importer =
                PgConnection::connect_with(&database.options().username(&login)).await?;
            edda_runtime::verify_importer_service(&mut importer).await?;
            let ordered = if reverse {
                [
                    (materials, DetailTier::BodyMaterials),
                    (details, DetailTier::BodyDetails),
                ]
            } else {
                [
                    (details, DetailTier::BodyDetails),
                    (materials, DetailTier::BodyMaterials),
                ]
            };
            for (extract, tier) in ordered {
                let source = PreparedSource::inspect(&extract.0)?;
                edda_ingestion::register_prepared_source(&mut importer, &source).await?;
                edda_ingestion::enqueue(&mut importer, &request(tier)).await?;
                let lease = edda_ingestion::claim(&mut importer, "strict-proof-worker", 120)
                    .await?
                    .context("lease unavailable")?;
                ensure!(
                    lease.source_id == source.id(),
                    "fixture selected different source bytes"
                );
                ensure!(
                    edda_ingestion::finish(&mut importer, &lease).await?["state"] == "complete"
                );
                edda_ingestion::mark_source_missing(&mut admin, source.id()).await?;
            }
            ensure!(
                proofs(&mut admin).await? == expected,
                "restricted SQL differed from owner pre-tier normalization proof"
            );
            ensure!(
                sqlx::query("UPDATE edda_catalog.body_observation SET normalized_body_sha256=NULL")
                    .execute(&mut importer)
                    .await
                    .is_err(),
                "importer could forge the equivalence proof directly"
            );
            let mut reader =
                PgConnection::connect_with(&database.options().username(&reader_login)).await?;
            let search = edda_search::search_material(
                &mut reader,
                PositionLy {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
                10.0,
                "polonium",
                10,
                false,
            )
            .await?;
            ensure!(
                search["results"].as_array().unwrap().len()
                    == usize::from(composition.get("polonium").is_some()),
                "real-reader material search conflated retained equivalent composition missingness"
            );
            let body = edda_catalog::read::read_body(
                &mut reader,
                &edda_catalog::read::SystemSelector::Address {
                    system_address: SystemAddress::new(42),
                },
                edda_domain::GameBodyId(1),
            )
            .await?;
            ensure!(
                body["body"]["material_status"]
                    == if composition.is_null() {
                        "unknown"
                    } else {
                        "complete"
                    }
            );
        }
    }
    Ok(())
}
