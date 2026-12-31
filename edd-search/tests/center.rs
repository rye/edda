//! A search refuses a center that was looked up before the catalog changed.

#[path = "../../edd-catalog/tests/common/mod.rs"]
mod common;
use anyhow::{Result, ensure};
use edd_domain::{PositionLy, SystemAddress};
use edd_search::{
	MaterialQuery, PublicCenterAlternative, PublicCenterLookup, PublicCenterMatch,
	PublicCenterResolution, PublicCenterSelector, resolve_public_center, search_material,
};
use edd_test_support::TestDatabase;
use serde_json::json;

#[tokio::test]
#[ignore = "disposable SQL public center lookup to material-query generation fencing"]
async fn resolved_public_center_generation_cannot_cross_a_catalog_change() -> Result<()> {
	let database = TestDatabase::create().await?;
	let mut db = database.connect().await?;
	edd_catalog::migrate(&mut db).await?;
	let fixture = common::Extract::for_system(
		u64::MAX,
		"Public Center",
		PositionLy {
			x: 1.0,
			y: 2.0,
			z: 3.0,
		},
		json!([
			common::body(1, "Body1", json!([]), json!({"polonium":1})),
			common::body(2, "Body2", json!([]), json!({"polonium":2}))
		]),
		"center-fence-initial",
	)?;
	edd_catalog::load_extract(&mut db, &fixture.0).await?;
	let selector = PublicCenterSelector::SystemAddress {
		system_address: SystemAddress::new(u64::MAX),
	};
	let lookup = edd_catalog::read::resolve_system(
		&mut db,
		&edd_catalog::read::SystemSelector::Address {
			system_address: SystemAddress::new(u64::MAX),
		},
		20,
	)
	.await?;
	let edd_catalog::read::LookupOutcome::Resolved(system) = lookup.outcome else {
		anyhow::bail!("known system was not found");
	};
	let lookup = PublicCenterLookup {
		catalog_generation: lookup.catalog_generation,
		found: PublicCenterMatch::Resolved(PublicCenterAlternative {
			system_address: system.system_address,
			name: system.name,
			position_ly: system.position_ly,
		}),
	};
	let PublicCenterResolution::Resolved {
		position,
		catalog_generation,
		metadata,
	} = resolve_public_center(&selector, lookup)?
	else {
		anyhow::bail!("known center did not resolve");
	};
	ensure!(metadata["system_address"] == "18446744073709551615");
	let mut query = MaterialQuery::new(position, 0.0, "polonium", 1);
	query.resolved_center_generation = Some(catalog_generation);
	let first = search_material(&mut db, &query).await?;
	ensure!(first.results.len() == 1 && first.has_more);
	let changed = common::Extract::for_system(
		42,
		"Later Public",
		PositionLy {
			x: 100.0,
			y: 0.0,
			z: 0.0,
		},
		json!([]),
		"center-fence-changed",
	)?;
	edd_catalog::load_extract(&mut db, &changed.0).await?;
	ensure!(
		search_material(&mut db, &query)
			.await
			.unwrap_err()
			.to_string()
			.starts_with("center_resolution_stale:"),
		"resolved coordinates were used in a different catalog snapshot"
	);
	query.cursor = first.next_cursor.clone();
	ensure!(
		search_material(&mut db, &query)
			.await
			.unwrap_err()
			.to_string()
			.starts_with("cursor_stale:")
	);
	Ok(())
}
