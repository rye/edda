//! An older dump ingested after a newer one must not regress newer facts.
use super::*;
use edda_test_support::IsolatedPostgres;

// Shaped like an older full dump: every system field and an extra carrier.
fn older_full_dump() -> Value {
	json!({
		"id64":7,"name":"Order Test","coords":{"x":1,"y":2,"z":3},
		"date":"2026-10-01T00:00:00Z",
		"population":100,"government":"Democracy","allegiance":"Federation",
		"bodies":[{"bodyId":1,"id64":1001,"name":"Order Test A 1","subType":"old","updateTime":"2026-10-01T00:00:00Z"}],
		"stations":[
			{"id":42,"name":"Old Port","type":"Coriolis Starport","updateTime":"2026-10-01T00:00:00Z",
			 "market":{"updateTime":"2026-10-01T00:00:00Z","commodities":[{"name":"Gold","symbol":"Gold","buyPrice":1,"sellPrice":1,"demand":0,"supply":5}]}},
			{"id":43,"name":"OLD-CAR","type":"Drake-Class Carrier","updateTime":"2026-10-01T00:00:00Z"}
		]
	})
}

// Shaped like a newer month dump: newer times, and some system fields omitted.
fn newer_month_dump() -> Value {
	json!({
		"id64":7,"name":"Order Test","coords":{"x":1,"y":2,"z":3},
		"date":"2026-12-01T00:00:00Z",
		"population":200,
		"bodies":[
			{"bodyId":1,"id64":1001,"name":"Order Test A 1","subType":"new","updateTime":"2026-12-01T00:00:00Z"},
			{"bodyId":2,"id64":1002,"name":"Order Test A 2","subType":"new body","updateTime":"2026-12-01T00:00:00Z"}
		],
		"stations":[
			{"id":42,"name":"New Port","type":"Coriolis Starport","updateTime":"2026-12-01T00:00:00Z",
			 "market":{"updateTime":"2026-12-01T00:00:00Z","commodities":[{"name":"Gold","symbol":"Gold","buyPrice":2,"sellPrice":2,"demand":0,"supply":9}]}}
		]
	})
}

async fn database(pg: &IsolatedPostgres) -> Result<PgConnection> {
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	sqlx::query("ALTER TABLE edda_galaxy.evidence ALTER COLUMN received_at SET DEFAULT '2025-01-01T00:00:00Z'::timestamptz")
		.execute(&mut db)
		.await?;
	Ok(db)
}

async fn state(db: &mut PgConnection) -> Result<(Value, Vec<String>, Vec<String>)> {
	let system = read_system(db, 7).await?.context("system")?;
	let entities = sqlx::query_scalar(
		"SELECT row_to_json(t)::text FROM (SELECT world,kind,key,data,provenance FROM edda_galaxy.entity ORDER BY world,kind,key) t",
	)
	.fetch_all(&mut *db)
	.await?;
	let record = sqlx::query_scalar(
		"SELECT row_to_json(t)::text FROM (
			SELECT s.address,s.ordinal,c.hash,c.refs,c.entries FROM edda_galaxy.system_record_location s
			JOIN edda_galaxy.system_record_chunk c ON c.hash=s.chunk ORDER BY s.address) t",
	)
	.fetch_all(&mut *db)
	.await?;
	Ok((system, entities, record))
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL dump-order precedence proof"]
async fn older_dump_after_newer_dump_keeps_newer_facts() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut forward = database(&pg).await?;
	let mut reverse = database(&pg).await?;
	for (reverse_order, db, order) in [
		(
			false,
			&mut forward,
			[
				(older_full_dump(), "full-old"),
				(newer_month_dump(), "month-new"),
			],
		),
		(
			true,
			&mut reverse,
			[
				(newer_month_dump(), "month-new"),
				(older_full_dump(), "full-old"),
			],
		),
	] {
		for (system, artifact) in order {
			let report = ingest_spansh_chunk(db, &[system], artifact).await?;
			let expected_drops = if artifact == "full-old" && reverse_order {
				22 // 16 record leaves and 6 projected fields.
			} else {
				0
			};
			assert_eq!(report.dropped_older_fields, expected_drops);
		}
	}
	let (system, entities, record) = state(&mut forward).await?;
	assert_eq!(
		(system.clone(), entities.clone(), record),
		state(&mut reverse).await?,
		"ingest order must not change the stored result"
	);
	// Newer facts win wherever both dumps carry them.
	assert_eq!(system["population"], 200);
	assert_eq!(system["date"], "2026-12-01T00:00:00Z");
	let body = |id: u64| {
		system["bodies"]
			.as_array()
			.unwrap()
			.iter()
			.find(|b| b["bodyId"] == id)
			.cloned()
	};
	assert_eq!(body(1).unwrap()["subType"], "new");
	assert!(body(2).is_some());
	let station = |id: u64| {
		system["stations"]
			.as_array()
			.unwrap()
			.iter()
			.find(|s| s["id"] == id)
			.cloned()
	};
	assert_eq!(station(42).unwrap()["name"], "New Port");
	assert_eq!(
		station(42).unwrap()["market"]["commodities"][0]["supply"],
		9
	);
	// Facts that only the older dump carries are kept, in either order. This
	// includes members the newer dump omits, such as a carrier that has moved.
	assert_eq!(system["government"], "Democracy");
	assert!(station(43).is_some());
	let projected: Value = serde_json::from_str(
		entities
			.iter()
			.find(|row| row.contains("\"kind\":\"station\",\"key\":\"42\""))
			.context("station entity")?,
	)?;
	assert_eq!(projected["data"]["name"], "New Port");
	let commodities = projected["data"]["market"]["commodities"]
		.as_object()
		.context("commodities")?;
	assert_eq!(commodities.values().next().context("gold")?["stock"], 9);
	pg.stop().await?;
	Ok(())
}

fn jump(at: &str, faction: &str) -> Value {
	json!({
		"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
		"header":{"gameversion":"4.0.0"},
		"message":{
			"event":"FSDJump","SystemAddress":7,"StarSystem":faction,
			"StarPos":[1,2,3],"timestamp":at,
			"Factions":[{"Name":faction}]
		}
	})
}

fn permutations(mut order: [usize; 5], start: usize, out: &mut Vec<[usize; 5]>) {
	if start == order.len() {
		out.push(order);
		return;
	}
	for index in start..order.len() {
		order.swap(start, index);
		permutations(order, start + 1, out);
		order.swap(start, index);
	}
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL observation permutation proof"]
#[expect(
	clippy::too_many_lines,
	reason = "one fixture computes the observation oracle and verifies each write order"
)]
async fn mixed_source_permutations_match_the_observation_oracle() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut old = older_full_dump();
	let mut new = newer_month_dump();
	old["factions"] = json!([{"Name":"Full"}]);
	new["factions"] = json!([{"Name":"Month"}]);
	new["date"] = json!("2026-11-01T00:30:00Z");
	new["timestamps"] = json!({"factions":"2026-11-01T00:00:00Z"});
	let middle = "2026-11-15T00:00:00Z";
	let live_a = jump(middle, "EDDN A");
	let mut live_b = jump(middle, "EDDN B");
	live_b["message"]["StarPos"] = json!([3, 2, 1]);
	let mut older_live = jump("2026-10-15T00:00:00Z", "Older EDDN");
	older_live["message"]["Factions"] = Value::Null;
	older_live["message"]["Population"] = json!(150);
	let future = jump("2198-01-01T00:00:00Z", "Future");
	let a = &live_a["message"];
	let b = &live_b["message"];

	// List the valid observations directly. The oracle does not use the
	// adapter, reconciliation code, or the production precedence comparator.
	let maximum = |candidates: &[(&str, &Value)]| {
		let (time, value) = candidates
			.iter()
			.copied()
			.max_by_key(|(time, value)| (*time, hash(value)))
			.unwrap();
		(time.to_owned(), value.clone())
	};
	let (_, population) = maximum(&[
		(old["date"].as_str().unwrap(), &old["population"]),
		("2026-11-01T00:00:00Z", &new["population"]),
		("2026-10-15T00:00:00Z", &older_live["message"]["Population"]),
	]);
	let (_, name) = maximum(&[
		(old["date"].as_str().unwrap(), &old["name"]),
		("2026-11-01T00:00:00Z", &new["name"]),
		(middle, &a["StarSystem"]),
		(middle, &b["StarSystem"]),
		("2026-10-15T00:00:00Z", &older_live["message"]["StarSystem"]),
	]);
	let (_, factions) = maximum(&[
		(old["date"].as_str().unwrap(), &old["factions"]),
		("2026-11-01T00:00:00Z", &new["factions"]),
		(middle, &a["Factions"]),
		(middle, &b["Factions"]),
	]);

	let observations = [
		(true, &old, "full-old"),
		(true, &new, "month-new"),
		(false, &live_a, "eddn-a"),
		(false, &live_b, "eddn-b"),
		(false, &older_live, "eddn-old"),
	];
	let mut orders = Vec::new();
	permutations([0, 1, 2, 3, 4], 0, &mut orders);
	let mut first = None;
	let mut database = database(&pg).await?;
	// Roll back each order so the fixed-size fixture does not accumulate a
	// separate database for every permutation.
	for (index, order) in orders.into_iter().enumerate() {
		let mut db = database.begin().await?;
		let mut order = order.to_vec();
		order.insert(index % 6, observations.len());
		for &i in &order {
			if i == observations.len() {
				let report = ingest_eddn(&mut db, &future, "future").await?;
				assert_eq!(report.skipped_future_patches, 1);
				continue;
			}
			let (is_dump, observation, source) = observations[i];
			if is_dump && index % 2 == 0 {
				let chunk =
					prepare_spansh_chunk(&mut db, Arc::from([observation.clone()]), source.into())
						.await?;
				ingest_prepared_spansh_chunk(&mut db, &chunk).await?;
			} else if is_dump {
				ingest_spansh_chunk(&mut db, std::slice::from_ref(observation), source).await?;
			} else {
				ingest_eddn(&mut db, observation, source).await?;
			}
		}

		let (system, entities, membership) = state(&mut db).await?;
		let packed = record(&mut db, "7").await?.context("packed system")?;
		assert_eq!(
			packed.system["factions"], new["factions"],
			"{order:?} record factions"
		);
		assert_eq!(
			packed.system["population"], population,
			"{order:?} record population"
		);
		assert_eq!(
			packed.stamps["/factions"][0],
			"2026-11-01T00:00:00.000000000Z"
		);
		let (data, provenance): (Value, Value) = sqlx::query_as(
			"SELECT data,provenance FROM edda_galaxy.entity WHERE world='live' AND kind='system' AND key='7'",
		)
		.fetch_one(&mut *db)
		.await?;
		let provenance = expand_provenance(&provenance, &data)?;
		assert_eq!(data["factions"], factions, "{order:?} projected factions");
		assert_eq!(data["name"], name, "{order:?} projected name");
		assert_eq!(
			provenance["name"][0],
			timestamp(&json!(middle))?,
			"{order:?} projected name clock"
		);
		assert_eq!(provenance["factions"][0], timestamp(&json!(middle))?);
		assert_eq!(
			system["population"], population,
			"{order:?} read population"
		);
		// Reads return observed factions with the dump's field names.
		assert_eq!(
			system["factions"],
			json!([{"name":factions[0]["Name"]}]),
			"{order:?} read factions"
		);
		assert_eq!(system["name"], name, "{order:?} read name");
		let snapshot = (system, entities, membership);
		assert_eq!(
			first.get_or_insert_with(|| snapshot.clone()),
			&snapshot,
			"{order:?} stored state"
		);
		db.rollback().await?;
	}
	pg.stop().await?;
	Ok(())
}
