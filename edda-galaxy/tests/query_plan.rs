use anyhow::Result;
use edda_galaxy::{CommodityQuery, find_commodity, migrate_online};
use edda_test_support::IsolatedPostgres;

fn query() -> CommodityQuery {
	CommodityQuery {
		commodity: "gold".into(),
		center_ly: [0., 0., 0.],
		radius_ly: 1000.,
		limit: 5,
		min_stock: 1,
		side: edda_domain::query::CommoditySide::Buy,
		min_demand: 1,
		quantity: None,
		max_age_seconds: None,
		include_carriers: true,
		min_pad: None,
		allow_inferred_pads: false,
		max_arrival_ls: None,
	}
}

async fn assert_regional_search_uses_xz(db: &mut sqlx::PgConnection) -> Result<()> {
	sqlx::query("SET enable_seqscan=off")
		.execute(&mut *db)
		.await?;
	let plan: Vec<String> =
		sqlx::query_scalar(&format!("EXPLAIN {}", include_str!("../src/search.sql")))
			.bind("gold")
			.bind(0_f64)
			.bind(0_f64)
			.bind(0_f64)
			.bind(17_f64)
			.bind(5_i64)
			.bind(None::<&str>)
			.bind(false)
			.bind(None::<f64>)
			.bind("1")
			.bind(Option::<i64>::None)
			.bind(true)
			.bind(false)
			.fetch_all(&mut *db)
			.await?;
	let plan = plan.join("\n");
	assert!(plan.contains("galaxy_system_xz"), "{plan}");
	sqlx::query("RESET enable_seqscan").execute(db).await?;
	Ok(())
}

#[tokio::test]
#[ignore = "owned PostgreSQL wide-radius TOAST regression"]
async fn wide_radius_preserves_exact_nearest_results() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	// Large TOAST documents must only be projected after spatial station lookup.
	// Compare expansion with a complete full-radius search, without imposing
	// a particular index choice on a small fixture.
	sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance) SELECT 'live','system',n::text,jsonb_build_object('name','Fixture '||n,'coords',jsonb_build_array(n%50,n%30,0)),jsonb_build_object('v',jsonb_build_array(jsonb_build_array('2026-01-01T00:00:00.000000000Z','fixture','fixture')),'x','{}'::jsonb) FROM generate_series(1,1500) n")
		.execute(&mut db).await?;
	sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance) SELECT 'live','station',n::text,jsonb_build_object('name','Port '||n,'position',jsonb_build_object('system','Fixture '||n,'systemAddress',n::text),'market',jsonb_build_object('system','Fixture '||n,'commodities',jsonb_build_object('gold',jsonb_build_object('stock',100,'buyPrice',42))),'unrelated_market_fields',repeat('fixture',15000)),jsonb_build_object('v',jsonb_build_array(jsonb_build_array('2026-01-01T00:00:00.000000000Z','fixture','fixture')),'x','{}'::jsonb) FROM generate_series(1,300) n")
		.execute(&mut db).await?;
	// Exercise both indexed identity branches, a renamed stable ID, and a name
	// whose second exact match is outside the requested spatial region.
	sqlx::query("UPDATE edda_galaxy.entity SET data=jsonb_set(data,'{position}',(data->'position')-'systemAddress') WHERE kind='station' AND key::integer%2=1 AND key<>'1'").execute(&mut db).await?;
	sqlx::query("UPDATE edda_galaxy.entity SET data=jsonb_set(data,'{name}','\"Renamed\"') WHERE kind='system' AND key='1'").execute(&mut db).await?;
	sqlx::query("INSERT INTO edda_galaxy.entity(world,kind,key,data) VALUES ('live','system','1501','{\"name\":\"Fixture 3\",\"coords\":[9999,0,0]}')").execute(&mut db).await?;

	sqlx::query("SET statement_timeout='2s'")
		.execute(&mut db)
		.await?;
	sqlx::query("ANALYZE edda_galaxy.entity")
		.execute(&mut db)
		.await?;
	let result = find_commodity(&mut db, &query()).await?;
	assert_eq!(result["results"].as_array().unwrap().len(), 5);
	assert!(
		result["results"]
			.as_array()
			.unwrap()
			.iter()
			.all(|r| r["stock"] == 100)
	);
	// Adaptive expansion must return the same complete, deterministic nearest
	// prefix as a single full-radius query, including ties and sparse regions.
	// The bare template uses the pre-filter predicates and result projection.
	for (radius, limit) in [(0., 5), (17., 5), (1000., 250), (1000., 1000)] {
		let expected: Vec<serde_json::Value> =
			sqlx::query_scalar(include_str!("../src/search.sql"))
				.bind("gold")
				.bind(0_f64)
				.bind(0_f64)
				.bind(0_f64)
				.bind(radius)
				.bind(i64::from(limit))
				.bind(None::<&str>)
				.bind(false)
				.bind(None::<f64>)
				.bind("1")
				.bind(Option::<i64>::None)
				.bind(true)
				.bind(false)
				.fetch_all(&mut db)
				.await?;
		let actual = find_commodity(
			&mut db,
			&CommodityQuery {
				radius_ly: radius,
				limit,
				..query()
			},
		)
		.await?;
		assert_eq!(
			serde_json::to_vec(&actual["results"])?,
			serde_json::to_vec(&expected)?
		);
		if limit == 1000 {
			let rows = actual["results"].as_array().unwrap();
			assert_eq!(rows.len(), 299);
			assert!(
				rows.iter()
					.any(|r| r["market_id"] == "1" && r["system_name"] == "Renamed")
			);
			assert!(!rows.iter().any(|r| r["market_id"] == "3"));
		}
	}
	assert_regional_search_uses_xz(&mut db).await?;
	// The bounded GIN strategy probe must handle absent and sparse symbols too.
	for symbol in ["unobserved", "rare"] {
		if symbol == "rare" {
			sqlx::query("UPDATE edda_galaxy.entity SET data=jsonb_set(data,'{market,commodities,rare}',jsonb_build_object('stock',100)) WHERE world='live' AND kind='station' AND key='1'").execute(&mut db).await?;
		}
		let result = find_commodity(
			&mut db,
			&CommodityQuery {
				commodity: symbol.into(),
				..query()
			},
		)
		.await?;
		assert_eq!(
			result["results"].as_array().unwrap().len(),
			usize::from(symbol == "rare")
		);
	}
	pg.stop().await?;
	Ok(())
}
