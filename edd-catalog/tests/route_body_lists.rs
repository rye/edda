//! The lists of bodies for a route: subtypes, the limit for each system, and what is incomplete.

mod common;

use anyhow::Result;
use common::{Extract, body};
use edd_catalog::{
	load_extract, migrate,
	read::{MAX_ROUTE_BODIES_PER_SYSTEM, read_route_body_lists},
};
use edd_domain::SystemAddress;
use edd_test_support::TestDatabase;
use serde_json::{Value, json};

#[tokio::test]
#[ignore = "explicit disposable PostgreSQL proof of scoped, bounded route body lists"]
async fn route_body_lists_preserve_scoped_subtypes_and_coverage() -> Result<()> {
	let database = TestDatabase::create().await?;
	let mut db = database.connect().await?;
	migrate(&mut db).await?;

	let system = |address: u64, name: &str, bodies: Vec<Value>| {
		json!({
			"system_address": address.to_string(), "name": name,
			"position_ly": {"x":0,"y":0,"z":0}, "bodies": bodies,
			"observed_at": null, "provider": "edsm"
		})
	};
	let mut star = body(1, "Route A 1", json!([]), json!({}));
	star["body_type"] = json!("Star");
	star["sub_type"] = json!("Neutron Star");
	star["landable"] = json!(false);
	let planets = (1..=MAX_ROUTE_BODIES_PER_SYSTEM as u64 + 1)
		.map(|id| body(id, &format!("Route B {id}"), json!([]), json!({})))
		.collect();
	let mut unknown = body(1, "Route C 1", json!([]), json!({}));
	unknown["sub_type"] = Value::Null;
	let extract = Extract::from_systems(
		&[
			system(u64::MAX, "Route A", vec![star]),
			system(41, "Route B", planets),
			system(42, "Route C", vec![unknown]),
		],
		"route-body-lists",
	)?;
	load_extract(&mut db, &extract.0).await?;

	let [a, b, c, missing] = [u64::MAX, 41, 42, 43].map(SystemAddress::new);
	let lists = read_route_body_lists(&mut db, &[a, b, c, missing]).await?;
	assert_eq!(lists.len(), 3);
	assert!(!lists.contains_key(&missing));
	assert_eq!(lists[&a].bodies[0].body_id, 1);
	assert_eq!(
		lists[&a].bodies[0].sub_type.as_deref(),
		Some("Neutron Star")
	);
	assert!(lists[&a].source_complete);
	assert!(!lists[&a].truncated);
	assert_eq!(lists[&b].bodies[0].body_id, 1);
	assert_eq!(lists[&b].bodies[0].sub_type.as_deref(), Some("Rocky body"));
	assert_eq!(lists[&b].bodies.len(), MAX_ROUTE_BODIES_PER_SYSTEM);
	assert!(lists[&b].truncated);
	assert!(lists[&c].bodies[0].sub_type.is_none());
	assert!(!lists[&c].source_complete);
	Ok(())
}
