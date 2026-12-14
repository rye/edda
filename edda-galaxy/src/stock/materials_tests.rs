use super::*;
use crate::{Implausible, ingest_eddn, migrate, migrate_online};
use edda_test_support::IsolatedPostgres;

const DAY_1: &str = "2026-10-01T00:00:00Z";
const DAY_2: &str = "2026-10-02T00:00:00Z";
const DAY_3: &str = "2026-10-03T00:00:00Z";

fn message(schema: &str, version: &str, time: &str, items: &Value) -> Value {
	json!({
		"$schemaRef":format!("https://eddn.edcd.io/schemas/{schema}"),
		"header":{"gameversion":version},
		"message":{"event":"FCMaterials","timestamp":time,"MarketID":42,"CarrierID":"AAA-00A",
			"Items":items}
	})
}
/// Each entry is a name with its price, stock and demand.
fn journal(time: &str, entries: &[(&str, u64, u64, u64)]) -> Value {
	let items = entries
		.iter()
		.map(|(name, price, stock, demand)| {
			json!({"id":1,"Name":format!("${name}_name;"),"Price":price,"Stock":stock,"Demand":demand})
		})
		.collect();
	let mut message = message("fcmaterials_journal/1", "4.0.0.0", time, &items);
	message["message"]["CarrierName"] = json!("DISPLAY NAME");
	message
}
fn capi(time: &str, items: &Value) -> Value {
	message("fcmaterials_capi/1", "CAPI-Live-market", time, items)
}
fn purchases(entries: &[(&str, u64, u64)]) -> Value {
	entries
		.iter()
		.map(|(name, price, left)| json!({"name":name,"price":price,"outstanding":left,"total":99}))
		.collect()
}
fn sales(entries: &[(&str, u64, u64)]) -> Value {
	if entries.is_empty() {
		return json!([]);
	}
	let sales = entries
		.iter()
		.enumerate()
		.map(|(id, (name, price, stock))| {
			let sale = json!({"id":id,"name":name,"price":price,"stock":stock});
			(id.to_string(), sale)
		});
	Value::Object(sales.collect())
}
fn both(selling: &[(&str, u64, u64)], buying: &[(&str, u64, u64)]) -> Value {
	json!({"sales":sales(selling),"purchases":purchases(buying)})
}
async fn add_carrier(db: &mut PgConnection, world: &str) -> Result<()> {
	sqlx::query(
		"INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance) VALUES
		 ($1,'system','7','{\"name\":\"Home\",\"coords\":[3,0,4]}',$2),
		 ($1,'station','42','{\"name\":\"AAA-00A\",\"type\":\"FleetCarrier\",
			\"position\":{\"system\":\"Home\",\"systemAddress\":\"7\"}}',$2)",
	)
	.bind(world)
	.bind(json!({"v":[["2026-01-01T00:00:00.000000000Z","h","s"]],"x":{}}))
	.execute(db)
	.await?;
	Ok(())
}
/// Kind, day, and each symbol with its price and quantity.
async fn lists(db: &mut PgConnection) -> Result<Value> {
	Ok(sqlx::query_scalar(
		"SELECT coalesce(jsonb_object_agg(kind,jsonb_build_array(
			extract(day FROM observed_at AT TIME ZONE 'UTC'),
			(SELECT coalesce(jsonb_agg(jsonb_build_array(s,items->s->'price',items->s->'quantity') ORDER BY s),'[]')
				FROM unnest(symbols) s))),'{}')
		 FROM edda_galaxy.station_stock
		 WHERE market_id='42' AND cardinality(symbols)=(SELECT count(*) FROM jsonb_object_keys(items))",
	)
	.fetch_one(db)
	.await?)
}
/// Physical row versions of everything a message could write.
async fn versions(db: &mut PgConnection) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(
		"SELECT concat_ws(' ',key,ctid,xmin) FROM edda_galaxy.entity
		 UNION ALL SELECT concat_ws(' ',hash,ctid,xmin) FROM edda_galaxy.evidence
		 UNION ALL SELECT concat_ws(' ',market_id,kind,ctid,xmin) FROM edda_galaxy.station_stock
		 ORDER BY 1",
	)
	.fetch_all(db)
	.await?)
}

#[test]
fn both_forms_give_the_same_two_lists() -> Result<()> {
	let parse = |envelope: &Value| super::lists(Identity::Materials, &envelope["message"]);
	// Orders without stock or demand are on neither side.
	let journal = journal(
		DAY_1,
		&[
			("GrapheneB", 20, 3, 0),
			("SoldOut", 5, 0, 0),
			("Aerogel", 10, 2, 0),
			("Weapon_Part", 30, 0, 4),
		],
	);
	let capi = capi(
		DAY_1,
		&both(
			&[("aerogel", 10, 2), ("soldout", 5, 0), ("grapheneb", 20, 3)],
			&[("weapon_part", 30, 4)],
		),
	);
	let expected = vec![
		List {
			kind: Kind::MaterialSale,
			symbols: vec!["aerogel".into(), "grapheneb".into()],
			items: Some(json!({"aerogel":{"price":10,"quantity":2},
				"grapheneb":{"price":20,"quantity":3}})),
		},
		List {
			kind: Kind::MaterialPurchase,
			symbols: vec!["weapon_part".into()],
			items: Some(json!({"weapon_part":{"price":30,"quantity":4}})),
		},
	];
	assert_eq!(parse(&journal)?, Some(expected));
	assert_eq!(parse(&journal)?, parse(&capi)?);

	// Empty lists are known, missing and null ones are not.
	for (items, kinds) in [
		(json!([]), vec![Kind::MaterialSale, Kind::MaterialPurchase]),
		(
			json!({"sales":[],"purchases":{}}),
			vec![Kind::MaterialSale, Kind::MaterialPurchase],
		),
		(json!({"sales":[]}), vec![Kind::MaterialSale]),
		(
			json!({"sales":null,"purchases":[]}),
			vec![Kind::MaterialPurchase],
		),
		(json!({}), vec![]),
		(Value::Null, vec![]),
	] {
		let lists = parse(&message("fcmaterials_capi/1", "", DAY_1, &items))?.unwrap();
		assert!(lists.iter().all(|list| list.symbols.is_empty()));
		let found: Vec<_> = lists.iter().map(|list| list.kind).collect();
		assert_eq!(found, kinds, "{items}");
	}
	Ok(())
}

#[test]
fn impossible_lists_are_refused_as_implausible() {
	let sale = |name: Value, price: Value, stock: Value| json!({"sales":{"1":{"name":name,"price":price,"stock":stock}}});
	let many = vec![json!({"name":"a","price":1,"outstanding":0}); 4_097];
	for (items, what) in [
		(json!("a"), "material list"),
		(json!({"sales":5}), "material list"),
		(json!([1]), "material name"),
		(json!([{"Price":1,"Stock":1,"Demand":0}]), "material name"),
		(sale(json!(""), json!(1), json!(1)), "material name"),
		(sale(json!("$;"), json!(1), json!(1)), "material name"),
		(
			sale(json!("a".repeat(129)), json!(1), json!(1)),
			"symbol length",
		),
		(sale(json!("a"), json!(-1), json!(1)), "material offer"),
		(sale(json!("a"), json!(1), json!(-1)), "material offer"),
		(sale(json!("a"), json!(1.5), json!(1)), "material offer"),
		(sale(json!("a"), Value::Null, json!(1)), "material offer"),
		(json!({"purchases":many}), "list length"),
		(
			json!({"purchases":purchases(&[("a", 1, 1), ("A", 2, 1)])}),
			"repeated material",
		),
	] {
		let error = super::lists(Identity::Materials, &json!({"Items":items})).unwrap_err();
		assert_eq!(
			error.downcast_ref::<Implausible>(),
			Some(&Implausible(what)),
			"{what}"
		);
	}
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn the_newest_side_wins_across_both_forms_in_every_order() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	add_carrier(&mut db, "live").await?;
	for (messages, expected) in [
		(
			[
				journal(DAY_1, &[("A", 1, 1, 0), ("B", 2, 0, 2)]),
				capi(DAY_3, &both(&[("a", 3, 3)], &[("c", 4, 4)])),
				journal(DAY_2, &[("D", 5, 5, 0)]),
			],
			json!({"material_sale":[3,[["a",3,3]]],"material_purchase":[3,[["c",4,4]]]}),
		),
		// An empty side is an observation. A missing one keeps the older list.
		(
			[
				journal(DAY_1, &[("A", 1, 1, 0), ("B", 2, 0, 2)]),
				capi(DAY_2, &json!({"sales":[]})),
				capi(DAY_3, &json!({})),
			],
			json!({"material_sale":[2,[]],"material_purchase":[1,[["b",2,2]]]}),
		),
		// Equal times: the longer list, then the symbol, then the price.
		(
			[
				journal(DAY_1, &[("A", 9, 9, 0), ("A", 9, 0, 9)]),
				capi(DAY_1, &both(&[("b", 1, 1)], &[("a", 9, 8), ("b", 1, 1)])),
				capi(DAY_1, &both(&[("b", 2, 1)], &[])),
			],
			json!({"material_sale":[1,[["b",2,1]]],"material_purchase":[1,[["a",9,8],["b",1,1]]]}),
		),
		// The same offers in the other form move only the time.
		(
			[
				journal(DAY_1, &[("A", 1, 1, 0)]),
				capi(DAY_3, &both(&[("a", 1, 1)], &[])),
				journal(DAY_2, &[]),
			],
			json!({"material_sale":[3,[["a",1,1]]],"material_purchase":[3,[]]}),
		),
	] {
		for order in [
			[0, 1, 2],
			[0, 2, 1],
			[1, 0, 2],
			[1, 2, 0],
			[2, 0, 1],
			[2, 1, 0],
		] {
			let mut tx = db.begin().await?;
			for i in order {
				ingest_eddn(&mut tx, &messages[i], "eddn").await?;
			}
			assert_eq!(lists(&mut tx).await?, expected, "{order:?}");
			let before = versions(&mut tx).await?;
			for message in messages.iter().chain(&messages) {
				let report = ingest_eddn(&mut tx, message, "replay").await?;
				assert!(report.ignored && report.reason.is_some(), "{report:?}");
			}
			assert_eq!(versions(&mut tx).await?, before, "{order:?}");
			tx.rollback().await?;
		}
	}
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn carriers_are_found_by_what_they_trade_and_never_changed() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let offers = journal(DAY_2, &[("Aerogel", 10, 2, 0), ("GrapheneB", 20, 0, 3)]);
	let entities =
		"SELECT coalesce(jsonb_agg(concat_ws(' ',ctid,xmin,to_jsonb(e)) ORDER BY kind),'[]')
		FROM edda_galaxy.entity e";

	// An unknown carrier is not created.
	let report = ingest_eddn(&mut db, &offers, "eddn").await?;
	assert_eq!(report.classification, "deferred_unlocated_or_ambiguous");
	assert_eq!(versions(&mut db).await?, [] as [&str; 0]);
	// Only the Live world has lists, whatever the other worlds know.
	add_carrier(&mut db, "unknown").await?;
	let mut unversioned = offers.clone();
	unversioned["header"] = json!({});
	assert!(ingest_eddn(&mut db, &unversioned, "eddn").await?.ignored);
	assert_eq!(lists(&mut db).await?, json!({}));

	add_carrier(&mut db, "live").await?;
	let before: Value = sqlx::query_scalar(entities).fetch_one(&mut db).await?;
	let report = ingest_eddn(&mut db, &offers, "eddn").await?;
	assert_eq!((report.classification, report.applied), ("applied", 2));
	for (time, reason) in [
		(DAY_2, "unchanged"),
		(DAY_1, "older_observation"),
		("2099-01-01T00:00:00Z", "future_observation"),
	] {
		let mut repeat = offers.clone();
		repeat["message"]["timestamp"] = json!(time);
		let report = ingest_eddn(&mut db, &repeat, "eddn").await?;
		assert_eq!(
			(report.classification, report.reason),
			("ignored", Some(reason))
		);
		assert_eq!(report.skipped_future_patches, u64::from(time > DAY_3));
	}

	let stock = read_station_stock(&mut db, 42).await?.unwrap()["stock"].clone();
	assert_eq!(
		stock,
		json!({
			"material_sale":{"symbols":["aerogel"],"observed_at":"2026-10-02T00:00:00.000000Z",
				"items":{"aerogel":{"price":10,"quantity":2}}},
			"material_purchase":{"symbols":["grapheneb"],"observed_at":"2026-10-02T00:00:00.000000Z",
				"items":{"grapheneb":{"price":20,"quantity":3}}},
		})
	);
	for (kind, name, found) in [
		(Kind::MaterialSale, "$Aerogel_name;", Some((10, 2))),
		(Kind::MaterialPurchase, "GrapheneB", Some((20, 3))),
		(Kind::MaterialPurchase, "Aerogel", None),
		(Kind::MaterialSale, "GrapheneB", None),
		(Kind::Module, "Aerogel", None),
	] {
		let rows = find_stock(&mut db, kind, name, [0.0; 3], 10.0, 9).await?;
		let expected = found.map(|(price, quantity)| {
			json!({"market_id":"42","station_name":"AAA-00A","station_type":"FleetCarrier",
				"system_address":"7","system_name":"Home","coords":[3,0,4],"distance_ly":5,
				"observed_at":"2026-10-02T00:00:00.000000Z","price":price,"quantity":quantity})
		});
		assert_eq!(rows, expected.into_iter().collect::<Vec<_>>(), "{name}");
	}
	let after: Value = sqlx::query_scalar(entities).fetch_one(&mut db).await?;
	assert_eq!(after, before, "a list changes no system or station");
	pg.stop().await?;
	Ok(())
}

/// Neither the time nor a price is indexed, so only new symbols reach the index.
#[tokio::test]
#[ignore = "requires owned isolated PostgreSQL"]
async fn repeats_and_price_changes_keep_the_symbol_index() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	add_carrier(&mut db, "live").await?;
	let names: Vec<String> = (0..150)
		.map(|n| format!("Fixture{:x}", n * 104_729_u64))
		.collect();
	let offers = |minute: u64, price: u64| {
		let entries: Vec<_> = names
			.iter()
			.map(|name| (name.as_str(), price, 1, 0))
			.collect();
		journal(&format!("2026-10-01T00:{minute:02}:00Z"), &entries)
	};
	ingest_eddn(&mut db, &offers(0, 1), "eddn").await?;
	let toast =
		"SELECT concat(pg_column_toast_chunk_id(symbols),' ',pg_column_toast_chunk_id(items))
		FROM edda_galaxy.station_stock WHERE kind='material_sale'";
	let stored: String = sqlx::query_scalar(toast).fetch_one(&mut db).await?;
	let chunks = |stored: &str| -> Vec<String> { stored.split(' ').map(str::to_owned).collect() };
	assert!(chunks(&stored).iter().all(|chunk| !chunk.is_empty()));
	for minute in 1..30 {
		ingest_eddn(&mut db, &offers(minute, 1), "eddn").await?;
	}
	let repeated: String = sqlx::query_scalar(toast).fetch_one(&mut db).await?;
	assert_eq!(repeated, stored, "an unchanged list is not written again");
	for minute in 30..60 {
		ingest_eddn(&mut db, &offers(minute, minute), "eddn").await?;
	}
	let repriced: String = sqlx::query_scalar(toast).fetch_one(&mut db).await?;
	assert_eq!(chunks(&repriced)[0], chunks(&stored)[0]);
	assert_ne!(chunks(&repriced)[1], chunks(&stored)[1]);
	sqlx::query("SELECT pg_stat_force_next_flush()")
		.execute(&mut db)
		.await?;
	let (updates, hot): (i64, i64) = sqlx::query_as(
		"SELECT n_tup_upd,n_tup_hot_upd FROM pg_stat_user_tables WHERE relname='station_stock'",
	)
	.fetch_one(&mut db)
	.await?;
	assert!(updates == 118 && hot == updates, "{hot} of {updates}");
	pg.stop().await?;
	Ok(())
}
