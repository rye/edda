use super::*;
use crate::tests::{Temp, query_test_app};
use anyhow::Context;
use axum::{
	Router,
	body::{Body, to_bytes},
	http::Request,
};
use edda_test_support::IsolatedPostgres;
use tower::ServiceExt;

const PATH: &str = "/v1/galaxy/systems:batch";
const READER: &str = "synthetic-reader-audience-token";
const MAX_ADDRESS: &str = "18446744073709551615";

async fn call(router: &Router, token: &str, body: Value) -> anyhow::Result<Response> {
	Ok(router
		.clone()
		.oneshot(
			Request::post(PATH)
				.header(header::AUTHORIZATION, format!("Bearer {token}"))
				.body(Body::from(serde_json::to_vec(&body)?))?,
		)
		.await?)
}

#[tokio::test]
async fn rejects_invalid_batches_before_opening_a_connection() -> anyhow::Result<()> {
	let temp = Temp::new();
	let router = super::super::router_with_pool(query_test_app(&temp), None);
	let addresses = |count| {
		(0..count)
			.map(|i: u64| (u64::MAX - i).to_string())
			.collect::<Vec<_>>()
	};
	for body in [
		json!({"addresses": addresses(257)}),
		json!({"addresses":[]}),
		json!({"addresses":["2", "02"]}),
		json!({"addresses":[2]}),
		json!({"addresses":["18446744073709551616"]}),
		json!({"addresses":["+1"]}),
		json!({"addresses":["1"],"include":["unsupported"]}),
	] {
		assert_eq!(
			call(&router, READER, body).await?.status(),
			StatusCode::BAD_REQUEST
		);
	}
	let body = json!({"addresses":addresses(256),"include":["body_signals","high_value_bodies"]});
	assert_eq!(
		call(&router, "synthetic-collector-audience-token", body.clone())
			.await?
			.status(),
		StatusCode::UNAUTHORIZED
	);
	assert_eq!(
		call(&router, READER, body).await?.status(),
		StatusCode::SERVICE_UNAVAILABLE
	);
	Ok(())
}

async fn seed(db: &mut PgConnection) -> anyhow::Result<()> {
	edda_galaxy::ingest_spansh_chunk(
		db,
		&[json!({
			"id64": u64::MAX,
			"name": "High",
			"coords": [1, 2, 3],
			"bodyCount": 4,
			"bodies": [
				{"bodyId": 1, "mainStar": false, "spectralClass": "M",
					"signals":{"updateTime":"2025-01-02T00:00:00Z",
						"signals":{"Biological":1},"genuses":["$Codex_Ent_Stratum_Genus_Name;"]}},
				{"bodyId": 0, "mainStar": true, "spectralClass": "K"},
				{"bodyId": 5, "type":"Planet", "subType":"Water world",
					"earthMasses":1, "terraformingState":"Terraformable",
					"updateTime":"2025-01-02T00:00:00Z"}
			],
			"date": "2025-01-02T00:00:00Z"
		})],
		"batch-fixture",
	)
	.await?;
	sqlx::raw_sql(
		r#"CREATE ROLE batch_reader LOGIN;
		 GRANT USAGE ON SCHEMA edda_galaxy TO batch_reader;
		 GRANT SELECT ON edda_galaxy.entity, edda_galaxy.body_signal TO batch_reader;
		 INSERT INTO edda_galaxy.entity (world,kind,key,data)
		 SELECT 'live','system',n::text,jsonb_build_object('name','Decoy ' || n)
		 FROM generate_series(1000,41000) n;
		 INSERT INTO edda_galaxy.entity (world,kind,key,data)
		 SELECT 'live','station',n::text,jsonb_build_object(
			'name','Decoy Station ' || n,'position',jsonb_build_object('systemAddress',n::text))
		 FROM generate_series(1000,41000) n;
		 UPDATE edda_galaxy.entity SET provenance =
			'{"v":[["2025-01-02"],["2025-01-01"]],"x":{"coords":1}}'
			WHERE world='live' AND kind='system' AND key='18446744073709551615';
		 INSERT INTO edda_galaxy.entity (world,kind,key,data,provenance) VALUES
		 ('live','system','2','{"name":"Low"}','{}'),
		 ('live','system','3','{"name":"Empty"}','{}'),
		 ('legacy','system','1','{"name":"Wrong world"}','{}'),
		 ('legacy','station','1','{"name":"Wrong station world","position":{"systemAddress":"18446744073709551615"}}','{}'),
		 ('live','station','1','{"name":"High Port","type":"Coriolis","position":{"systemAddress":"18446744073709551615"},"landingPads":{"large":0},"services":["Refuel"],"distanceToArrival":0,"market":{"privateToFixture":true}}','{}'),
		 ('live','station','2','{"name":"Low Port","type":"Outpost","padInferredFromType":"medium","position":{"systemAddress":"2"}}','{}');
		 ANALYZE edda_galaxy.entity;"#,
	)
	.execute(db)
	.await?;
	Ok(())
}

async fn assert_index_plans(db: &mut PgConnection) -> anyhow::Result<()> {
	let mut addresses = vec![MAX_ADDRESS.to_owned(), "2".to_owned(), "1".to_owned()];
	addresses.extend((3..256).map(|i| i.to_string()));
	for (query, index) in [
		(SYSTEMS, "entity_pkey"),
		(STATIONS, "galaxy_station_address"),
		(BODY_SIGNALS, "body_signal_pkey"),
		(HIGH_VALUE_BODIES, "body_value_pkey"),
	] {
		let lines: Vec<String> = sqlx::query_scalar(&format!("EXPLAIN {query}"))
			.bind(&addresses)
			.bind(i32::try_from(RESPONSE_BYTES)?)
			.fetch_all(&mut *db)
			.await?;
		let plan = lines.join("\n");
		assert!(plan.contains(index), "{plan}");
		assert!(!plan.contains("Seq Scan on entity"), "{plan}");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL batch HTTP and query-plan proof"]
async fn batch_uses_only_projections_and_indexed_lookups() -> anyhow::Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edda_galaxy::migrate_online(&mut db)
		.await
		.context("migrate batch fixture")?;
	// The fixture writer seeds 80,000 decoys under utility scheduling.
	// The route still applies its normal timeout on the reader connection.
	sqlx::query("SET statement_timeout = '30s'")
		.execute(&mut db)
		.await?;
	seed(&mut db).await.context("seed batch fixture")?;
	assert_index_plans(&mut db)
		.await
		.context("explain batch fixture lookups")?;

	// Exercise availability against a pre-0054 reader schema first.
	sqlx::query("ALTER TABLE edda_galaxy.body_value RENAME TO body_value_fixture")
		.execute(&mut db)
		.await?;
	let pool = sqlx::PgPool::connect_lazy_with(database.options().username("batch_reader"));
	let temp = Temp::new();
	let router = super::super::router_with_pool(query_test_app(&temp), Some(pool));
	let request = json!({"addresses":["2","1",MAX_ADDRESS,"3"],"include":["body_signals","high_value_bodies"]});
	let response = call(&router, READER, request.clone()).await?;
	assert_eq!(response.status(), StatusCode::OK);
	assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
	let mut value: Value =
		serde_json::from_slice(&to_bytes(response.into_body(), RESPONSE_BYTES).await?)?;
	let signals = value["systems"][2]
		.as_object_mut()
		.context("found system")?
		.remove("body_signals")
		.context("projected signals")?;
	let signals = signals.as_array().context("signal rows")?;
	assert_eq!(signals.len(), 1);
	assert_eq!(signals[0]["body_id"], 1);
	assert_eq!(signals[0]["signal_counts"], json!({"biological":1}));
	assert_eq!(
		signals[0]["genuses"],
		json!(["$Codex_Ent_Stratum_Genus_Name;"])
	);
	assert!(signals[0].get("system_address").is_none());
	assert_eq!(
		value,
		json!({
			"systems":[
				{"address":"2","status":"found","name":"Low","body_signals":[],"stations":[
					{"name":"Low Port","type":"Outpost","padInferredFromType":"medium"}
				]},
				{"address":"1","status":"unknown"},
				{"address":MAX_ADDRESS,"status":"found","name":"High","coords":[1,2,3],"mainStarClass":"K",
				 "bodyCount":4,"observed_at":"2025-01-01","stations":[
					{"name":"High Port","type":"Coriolis","landingPads":{"large":0},"services":["Refuel"],"distanceToArrival":0}
				 ]},
				{"address":"3","status":"found","name":"Empty","stations":[],"body_signals":[]}
			],
			"includes":{"body_signals":"available","high_value_bodies":"unavailable"}
		})
	);

	sqlx::raw_sql(
		"ALTER TABLE edda_galaxy.body_value_fixture RENAME TO body_value;
		 GRANT SELECT ON edda_galaxy.body_value TO batch_reader;",
	)
	.execute(&mut db)
	.await?;
	let response = call(&router, READER, request.clone()).await?;
	assert_eq!(response.status(), StatusCode::OK);
	let value: Value =
		serde_json::from_slice(&to_bytes(response.into_body(), RESPONSE_BYTES).await?)?;
	assert_eq!(value["includes"]["high_value_bodies"], "available");
	let estimates = value["systems"][2]["high_value_bodies"]
		.as_array()
		.context("value rows")?;
	assert_eq!(estimates.len(), 1);
	assert_eq!(estimates[0]["body_id"], 5);
	assert_eq!(estimates[0]["est_value_unmapped"], 283_629);
	assert!(
		estimates[0]["est_value_mapped"]
			.as_u64()
			.is_some_and(|value| value > 300_000)
	);
	assert!(estimates[0].get("system_address").is_none());
	assert_eq!(value["systems"][3]["high_value_bodies"], json!([]));

	for (bytes, keys) in [(1_048_576, &["1"][..]), (600_000, &["1", "2"][..])] {
		sqlx::query("UPDATE edda_galaxy.entity SET data = data || jsonb_build_object('services',repeat('x',$1))
			WHERE world='live' AND kind='station' AND key=ANY($2)")
			.bind(bytes)
			.bind(keys)
			.execute(&mut db)
			.await?;
		let response = call(&router, READER, request.clone()).await?;
		assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
		let value: Value =
			serde_json::from_slice(&to_bytes(response.into_body(), RESPONSE_BYTES).await?)?;
		assert_eq!(value["error"], "galaxy_batch_response_too_large");
	}
	pg.stop().await?;
	Ok(())
}
