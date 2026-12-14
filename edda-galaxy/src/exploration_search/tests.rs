use super::{ExplorationSearchBudget, Source, add_details, bind, find_exploration_target};
use crate::{grant_reader, migrate_online, nearest::beyond};
use anyhow::Result;
use chrono::{SecondsFormat, TimeDelta, Utc};
use edda_domain::query::{
	ExplorationKind, ExplorationQuery, ExplorationSort, atmosphere_type, genus_symbol,
};
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::time::Duration;

const DAY: i64 = 86_400;
const KINDS: [&str; 3] = ["value", "biology", "first_footfall"];

/// One body with a row in each table that can hold it.
#[derive(Clone, Debug, Default)]
struct Body {
	address: u64,
	id: u64,
	coords: [f64; 3],
	arrival: Option<f64>,
	/// Absent for an unknown time, and negative for one in the future.
	seen_days_ago: Option<i64>,
	value: i64,
	landable_signal: Option<bool>,
	landable_report: Option<bool>,
	count: Option<u32>,
	genera: Vec<&'static str>,
	gravity: Option<f64>,
	atmosphere: Option<&'static str>,
	footfalled: bool,
	population: Option<u64>,
}

impl Body {
	fn row(&self) -> Value {
		let clock = |days: i64| {
			(Utc::now() - TimeDelta::days(days)).to_rfc3339_opts(SecondsFormat::Nanos, true)
		};
		let unknown = || crate::UNKNOWN_SPANSH_TIME.to_owned();
		json!({
			"address": self.address.to_string(), "body": self.id,
			"x": self.coords[0], "y": self.coords[1], "z": self.coords[2],
			"arrival": self.arrival, "seen": self.seen_days_ago.map_or_else(unknown, clock),
			// Genera come from an older report than the counts.
			"genus_seen": self.seen_days_ago.map_or_else(unknown, |days| clock(days + 1000)),
			"value": self.value, "landable": self.landable_signal,
			"counts": self.count.map(|n| if n == 0 { json!({"geological": 3}) } else { json!({"biological": n}) }),
			"genera": self.genera.iter().map(|g| genus_symbol(g).unwrap()).collect::<Vec<_>>(),
			"gravity": self.gravity, "atmosphere": self.atmosphere, "footfalled": self.footfalled,
			"report": self.landable_report, "population": self.population,
		})
	}

	fn distance(&self, center: [f64; 3]) -> f64 {
		let [x, y, z] = [0, 1, 2].map(|axis| self.coords[axis] - center[axis]);
		(x * x + y * y + z * z).sqrt()
	}

	fn matches(&self, query: &ExplorationQuery) -> bool {
		let at_most = |value: Option<f64>, bound: Option<f64>| {
			bound.is_none_or(|bound| value.is_some_and(|value| value <= bound))
		};
		let recent = query.max_age_seconds.is_none_or(|age| {
			self.seen_days_ago
				.is_some_and(|days| (0..=age.cast_signed()).contains(&(days * DAY)))
		});
		let landable = self.landable_signal == Some(true);
		recent
			&& at_most(self.arrival, query.max_arrival_ls)
			&& match query.kind {
				ExplorationKind::Value => {
					query
						.min_value
						.is_none_or(|min| self.value >= min.cast_signed())
						&& (!query.landable_only || landable || self.landable_report == Some(true))
				}
				ExplorationKind::Biology => {
					let unconfirmed = self.genera.is_empty();
					(!unconfirmed || self.count.is_some_and(|n| n > 0))
						&& query.genus.as_ref().is_none_or(|genus| {
							self.genera.iter().any(|g| g.eq_ignore_ascii_case(genus))
								|| (unconfirmed && query.include_unconfirmed)
						})
						&& query
							.min_bio_count
							.is_none_or(|min| self.count.is_some_and(|n| n >= min))
						&& (!query.landable_only || landable)
						&& at_most(self.gravity, query.max_gravity_g)
						&& query.atmosphere.as_ref().is_none_or(|wanted| {
							self.atmosphere
								.is_some_and(|a| atmosphere_type(a) == atmosphere_type(wanted))
						})
				}
				ExplorationKind::FirstFootfall => {
					!self.footfalled && self.population.is_none_or(|n| n == 0)
				}
			}
	}
}

async fn insert(db: &mut PgConnection, bodies: &[Body]) -> Result<()> {
	let rows = Value::Array(bodies.iter().map(Body::row).collect());
	sqlx::raw_sql(
		"CREATE TEMP TABLE IF NOT EXISTS fixture(address text, body numeric, x float8, y float8, z float8,
			arrival float8, seen timestamptz, genus_seen timestamptz, value bigint, landable boolean,
			counts jsonb, genera text[], gravity float8, atmosphere text, footfalled boolean,
			report boolean, population bigint);
		 TRUNCATE fixture",
	)
	.execute(&mut *db)
	.await?;
	sqlx::query(
		"INSERT INTO fixture SELECT * FROM jsonb_populate_recordset(NULL::pg_temp.fixture,$1)",
	)
	.bind(rows)
	.execute(&mut *db)
	.await?;
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.body_value(x,y,z,earth_masses,distance_to_arrival_ls,est_value_unmapped,
			est_value_mapped,observed_at,source,system_address,body_id,sub_type,terraform_state)
		 SELECT x,y,z,1,arrival,value/3,value,seen,2,address,body,'Water world','Terraformable' FROM fixture;
		 INSERT INTO edda_galaxy.body_signal(x,y,z,gravity_g,distance_to_arrival_ls,counts_at,genuses_at,
			landable,system_address,body_id,sub_type,atmosphere_type,signal_counts,genuses)
		 SELECT x,y,z,gravity,arrival,seen,genus_seen,landable,address,body,'Rocky body',atmosphere,counts,
			nullif(genera,'{}') FROM fixture;
		 INSERT INTO edda_galaxy.body_footfall(x,y,z,distance_to_arrival_ls,observed_at,footfalled,
			system_address,body_id)
		 SELECT CASE WHEN NOT footfalled THEN x END,CASE WHEN NOT footfalled THEN y END,
			CASE WHEN NOT footfalled THEN z END,CASE WHEN NOT footfalled THEN arrival END,
			seen,footfalled,address,body FROM fixture;
		 INSERT INTO edda_galaxy.entity(world,kind,key,data)
		 SELECT DISTINCT 'live','system',address,jsonb_strip_nulls(jsonb_build_object(
			'name','System '||address,'population',population)) FROM fixture;
		 INSERT INTO edda_galaxy.entity(world,kind,key,data)
		 SELECT 'live','body',address||':'||body,jsonb_build_object(
			'name','System '||address||' '||body,'subType','Icy body','isLandable',report)
		 FROM fixture WHERE report IS NOT NULL",
	)
	.execute(db)
	.await?;
	Ok(())
}

async fn search(db: &mut PgConnection, query: &Value, center: [f64; 3]) -> Result<Value> {
	let query = serde_json::from_value(query.clone())?;
	find_exploration_target(db, &query, center, ExplorationSearchBudget::default()).await
}

fn ids(value: &Value) -> Vec<(u64, u64)> {
	let id = |row: &Value, field: &str| row[field].as_str().unwrap().parse().unwrap();
	let rows = value["results"].as_array().unwrap();
	rows.iter()
		.map(|row| (id(row, "system_address"), id(row, "body_id")))
		.collect()
}

/// The exact results, counting only bodies nearer than `within` if it is given.
fn expected(
	bodies: &[Body],
	query: &ExplorationQuery,
	center: [f64; 3],
	within: Option<f64>,
) -> Vec<(u64, u64)> {
	let mut rows: Vec<_> = bodies
		.iter()
		.filter(|body| body.matches(query))
		.map(|body| (body.distance(center), body))
		.filter(|(distance, _)| {
			*distance <= query.radius_ly && within.is_none_or(|reached| beyond(reached, *distance))
		})
		.collect();
	rows.sort_by(|(a, left), (b, right)| {
		let by_value = match query.sort {
			ExplorationSort::Value => right.value.cmp(&left.value),
			ExplorationSort::Distance => std::cmp::Ordering::Equal,
		};
		by_value
			.then(a.total_cmp(b))
			.then((left.address, left.id).cmp(&(right.address, right.id)))
	});
	rows.truncate(query.limit as usize);
	rows.into_iter()
		.map(|(_, body)| (body.address, body.id))
		.collect()
}

/// A small deterministic generator, so failures reproduce.
struct Random(u64);
impl Random {
	fn below(&mut self, bound: u64) -> u64 {
		self.0 ^= self.0 << 13;
		self.0 ^= self.0 >> 7;
		self.0 ^= self.0 << 17;
		self.0 % bound
	}
	fn one_in(&mut self, n: u64) -> bool {
		self.below(n) == 0
	}
	fn pick<T: Copy>(&mut self, values: &[T]) -> T {
		let index = self.below(values.len() as u64);
		values[usize::try_from(index).unwrap()]
	}
	/// Whole light years in `-extent..=extent`, so ties are common.
	fn coordinate(&mut self, extent: u32) -> f64 {
		let offset = self.below(u64::from(2 * extent + 1));
		f64::from(u32::try_from(offset).unwrap()) - f64::from(extent)
	}
}

fn random_bodies(random: &mut Random, systems: u64) -> Vec<Body> {
	let mut bodies = Vec::new();
	for address in 1..=systems {
		let extent = random.pick(&[20, 100, 1000]);
		// Many systems lie far above or below the search plane.
		let height = random.pick(&[5, 100, 5000]);
		let coords = [extent, height, extent].map(|extent| random.coordinate(extent));
		let population = random.pick(&[None, None, None, Some(0), Some(50)]);
		// The bodies of one system tie on distance, across one digit in the ID.
		for id in 8..=8 + random.below(4) {
			bodies.push(Body {
				address,
				id,
				coords,
				arrival: random.pick(&[None, Some(0.0), Some(10.5), Some(900.0), Some(40_000.0)]),
				seen_days_ago: random.pick(&[None, Some(-2), Some(0), Some(9), Some(200)]),
				// Few distinct values, so ties on value are common too.
				value: 300_000 + 100_000 * random.below(12).cast_signed(),
				landable_signal: random.pick(&[None, Some(true), Some(false)]),
				landable_report: random.pick(&[None, None, Some(true), Some(false)]),
				count: random.pick(&[None, Some(0), Some(1), Some(2), Some(7)]),
				genera: random
					.pick::<&[&str]>(&[&[], &[], &["Bacterium"], &["Stratum", "Tussock"]])
					.to_vec(),
				gravity: random.pick(&[None, Some(0.05), Some(0.3), Some(2.5)]),
				atmosphere: random.pick(&[
					None,
					Some("thin ammonia"),
					Some("thin sulfur dioxide"),
					Some("thin sulphur dioxide"),
				]),
				footfalled: random.one_in(4),
				population,
			});
		}
	}
	bodies
}

fn random_query(random: &mut Random, kind: &str) -> Value {
	let mut query = json!({
		"kind": kind,
		"radius_ly": random.pick(&[0.0, 15.0, 100.0, 750.5, 100_000.0]),
		"limit": random.pick(&[1, 7, 20, 100]),
	});
	if random.one_in(4) {
		query["max_arrival_ls"] = json!(random.pick(&[0.0, 10.5, 1000.0]));
	}
	// Half days keep the fixture clocks away from the cutoffs.
	if random.one_in(4) {
		query["max_age_seconds"] = json!(DAY / 2 + DAY * random.pick(&[0, 10, 300]));
	}
	query["landable_only"] = json!(random.one_in(3));
	if kind == "value" {
		query["sort"] = json!(random.pick(&["distance", "value"]));
		if random.one_in(2) {
			query["min_value"] = json!(random.pick(&[500_000, 1_300_000, 1_400_001]));
		}
	}
	if kind == "biology" {
		if random.one_in(2) {
			query["genus"] = json!(random.pick(&["stratum", "Tussock", "Bacterium", "Recepta"]));
			query["include_unconfirmed"] = json!(random.one_in(2));
		}
		if random.one_in(3) {
			query["min_bio_count"] = json!(random.pick(&[1, 2, 7]));
		}
		if random.one_in(4) {
			query["max_gravity_g"] = json!(0.3);
		}
		if random.one_in(4) {
			query["atmosphere"] = json!(random.pick(&["thin ammonia", "Thin sulfur dioxide"]));
		}
	}
	query
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL randomized exploration search proof"]
async fn results_equal_a_brute_force_reference_for_every_kind() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let mut random = Random(0x9e37_79b9_7f4a_7c15);
	let bodies = random_bodies(&mut random, 2500);
	insert(&mut db, &bodies).await?;
	for kind in KINDS {
		let mut matched = 0;
		for _ in 0..120 {
			let input = random_query(&mut random, kind);
			let query: ExplorationQuery = serde_json::from_value(input.clone())?;
			let center = [
				random.coordinate(100),
				random.pick(&[0.0, 60.0, -4000.0]),
				random.coordinate(100),
			];
			let result = search(&mut db, &input, center).await?;
			assert_eq!(result["search_complete"], true, "{input}");
			let exact = expected(&bodies, &query, center, None);
			assert_eq!(ids(&result), exact, "{input} near {center:?}");
			matched += usize::from(!exact.is_empty());
		}
		assert!(matched > 50, "only {matched} {kind} searches found a body");
	}
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL exploration search budget proof"]
async fn an_exhausted_budget_returns_an_exact_partial_answer() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let bodies = random_bodies(&mut Random(7), 2500);
	insert(&mut db, &bodies).await?;
	let center = [3.0, 10.0, -4.0];
	for input in [
		// Too few bodies match to settle the limit within the budget.
		json!({"kind":"value","radius_ly":5000,"limit":100,"min_value":1_400_000}),
		// The highest values seen can lie beyond the distance covered.
		json!({"kind":"value","radius_ly":5000,"limit":7,"sort":"value"}),
		json!({"kind":"biology","radius_ly":5000,"limit":100,"genus":"Stratum"}),
		json!({"kind":"first_footfall","radius_ly":5000,"limit":100,"max_age_seconds":DAY / 2}),
	] {
		for (visits, time) in [(500, Duration::from_secs(60)), (1_000_000, Duration::ZERO)] {
			let budget = ExplorationSearchBudget { visits, time };
			let query: ExplorationQuery = serde_json::from_value(input.clone())?;
			let result = find_exploration_target(&mut db, &query, center, budget).await?;
			assert_eq!(result["search_complete"], false, "{input}");
			let reached = result["searched_radius_ly"].as_f64().unwrap();
			assert!(reached > 0.0 && reached < 5000.0, "{input}: {reached}");
			let exact = expected(&bodies, &query, center, Some(reached));
			assert!(!exact.is_empty() || time.is_zero(), "{input}");
			assert_eq!(ids(&result), exact, "{input}");
			assert!(result["limitations"].to_string().contains("work budget"));
		}
	}
	pg.stop().await?;
	Ok(())
}

fn age(row: &mut Value) -> Option<i64> {
	row["observed_at"] = json!(row["observed_at"].is_string());
	row["observation_age_seconds"].take().as_i64()
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL exploration search row proof"]
async fn rows_carry_the_facts_they_were_chosen_by() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let body = Body {
		address: u64::MAX,
		id: 7,
		coords: [3.0, 4.0, 0.0],
		arrival: Some(12.5),
		seen_days_ago: Some(2),
		value: 900_000,
		landable_signal: Some(false),
		landable_report: Some(true),
		count: Some(3),
		genera: vec!["Stratum"],
		gravity: Some(0.25),
		atmosphere: Some("thin neon rich"),
		population: Some(0),
		..Body::default()
	};
	insert(&mut db, &[body]).await?;
	sqlx::query(
		"UPDATE edda_galaxy.body_signal SET genuses=genuses||'$Codex_Ent_Future_Genus_Name;'::text",
	)
	.execute(&mut db)
	.await?;
	let address = u64::MAX.to_string();
	let shared = json!({
		"system_address": address, "system_name": format!("System {address}"),
		"body_id": "7", "body_name": format!("System {address} 7"),
		"coords": [3, 4, 0], "distance_ly": 5.0, "distance_to_arrival_ls": 12.5,
		"observed_at": true, "observation_age_seconds": null,
	});
	let stratum = genus_symbol("Stratum").unwrap();
	for (kind, facts) in KINDS.into_iter().zip([
		// Either report of a landable surface is enough.
		json!({"sub_type":"Water world","terraform_state":"Terraformable","landable":true,
			"est_value_mapped":900_000,"est_value_unmapped":300_000}),
		json!({"sub_type":"Rocky body","landable":false,"biological_count":3,"confirmation":"dss",
			"genuses":[stratum,"$Codex_Ent_Future_Genus_Name;"],
			"genus_names":["Stratum","$Codex_Ent_Future_Genus_Name;"],
			"genuses_observed_at":true,"gravity_g":0.25,"atmosphere_type":"thin neon-rich"}),
		json!({"sub_type":"Icy body","landable":true,"system_population":0,
			"footfall_status":"no_footfall_reported"}),
	]) {
		let mut result = search(&mut db, &json!({"kind":kind,"radius_ly":5}), [0.0; 3]).await?;
		let row = &mut result["results"][0];
		let seconds = age(row).unwrap();
		assert!((2 * DAY..2 * DAY + 600).contains(&seconds), "{seconds}");
		if kind == "biology" {
			// The genera keep the time of their own, older report.
			row["genuses_observed_at"] = json!(row["genuses_observed_at"].is_string());
		}
		let mut wanted = shared.clone();
		wanted
			.as_object_mut()
			.unwrap()
			.extend(facts.as_object().unwrap().clone());
		assert_eq!(*row, wanted);
		assert_eq!(result["world"], "live");
		assert_eq!(result["coverage"], "partial");
		assert_eq!(result["center_ly"], json!([0.0, 0.0, 0.0]));
		assert_eq!(result["searched_radius_ly"], 5.0);
		assert_eq!(result["search_complete"], true);
	}
	let footfall = search(&mut db, &json!({"kind":"first_footfall"}), [0.0; 3]).await?;
	let text = footfall.to_string().to_lowercase();
	assert!(text.contains("no footfall reported") && text.contains("recent public scans"));
	assert!(!text.contains("unvisited") && !text.contains("first"));
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL unknown exploration facts proof"]
async fn unknown_facts_are_null_and_satisfy_no_cutoff() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	// Everything optional is unknown, except that biology has to be reported.
	let bare = Body {
		address: 5,
		id: 1,
		value: 400_000,
		count: Some(2),
		..Body::default()
	};
	insert(&mut db, &[bare]).await?;
	sqlx::query("UPDATE edda_galaxy.body_value SET terraform_state=NULL")
		.execute(&mut db)
		.await?;
	for (kind, fields) in KINDS.into_iter().zip([
		&["terraform_state", "landable"][..],
		&[
			"landable",
			"gravity_g",
			"atmosphere_type",
			"genuses_observed_at",
		],
		&["sub_type", "system_population"],
	]) {
		let found = search(&mut db, &json!({"kind":kind}), [0.0; 3]).await?;
		let row = &found["results"][0];
		for field in fields.iter().chain(&[
			"body_name",
			"distance_to_arrival_ls",
			"observed_at",
			"observation_age_seconds",
		]) {
			assert_eq!(row.get(*field), Some(&Value::Null), "{kind} {field}");
		}
		assert_eq!(row["system_name"], "System 5");
		for cutoff in [
			json!({"max_arrival_ls":1e9}),
			json!({"max_age_seconds":3_153_600_000_u64}),
		] {
			let mut query = cutoff;
			query["kind"] = json!(kind);
			assert_eq!(
				ids(&search(&mut db, &query, [0.0; 3]).await?),
				[],
				"{query}"
			);
		}
	}
	for (query, found) in [
		(json!({"kind":"value","landable_only":true}), false),
		(json!({"kind":"biology","landable_only":true}), false),
		(json!({"kind":"biology","max_gravity_g":9}), false),
		(json!({"kind":"biology","atmosphere":"thin argon"}), false),
		(json!({"kind":"biology","min_bio_count":2}), true),
		(json!({"kind":"biology","genus":"Stratum"}), false),
		(
			json!({"kind":"biology","genus":"Stratum","include_unconfirmed":true}),
			true,
		),
	] {
		let result = search(&mut db, &query, [0.0; 3]).await?;
		assert_eq!(!ids(&result).is_empty(), found, "{query}");
		if found {
			assert_eq!(result["results"][0]["confirmation"], "fss_only");
			assert_eq!(result["results"][0]["genuses"], json!([]));
			assert_eq!(result["results"][0]["genus_names"], json!([]));
		}
	}
	// A body seen without biology, or with only geology, is no target.
	sqlx::query("UPDATE edda_galaxy.body_signal SET signal_counts='{\"geological\":4}'")
		.execute(&mut db)
		.await?;
	let query = json!({"kind":"biology","genus":"Stratum","include_unconfirmed":true});
	assert_eq!(ids(&search(&mut db, &query, [0.0; 3]).await?), []);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL biology report proof"]
async fn biology_leaves_out_rings_and_takes_the_newest_report() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let bodies: Vec<_> = (1..=4)
		.map(|address| Body {
			address,
			id: 1,
			seen_days_ago: Some(30),
			count: Some(1),
			genera: vec!["Stratum"],
			..Body::default()
		})
		.collect();
	insert(&mut db, &bodies).await?;
	sqlx::raw_sql(
		"UPDATE edda_galaxy.body_signal SET ring_name='A Ring', counts_at=now() WHERE system_address='1';
		 UPDATE edda_galaxy.body_signal SET genuses_at=now()-'1 hour'::interval WHERE system_address='2';
		 UPDATE edda_galaxy.body_signal SET genuses_at=now()-'1 hour'::interval, counts_at=NULL
			WHERE system_address='3'",
	)
	.execute(&mut db)
	.await?;
	let found = search(&mut db, &json!({"kind":"biology"}), [0.0; 3]).await?;
	assert_eq!(ids(&found), [(2, 1), (3, 1), (4, 1)]);
	let query = json!({"kind":"biology","max_age_seconds":DAY});
	let recent = search(&mut db, &query, [0.0; 3]).await?;
	assert_eq!(ids(&recent), [(2, 1), (3, 1)]);
	for row in recent["results"].as_array().unwrap() {
		assert_eq!(row["observed_at"], row["genuses_observed_at"]);
	}
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL populated system exploration proof"]
async fn footfall_targets_leave_out_populated_systems_without_shortening_results() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let bodies: Vec<_> = (0_u32..80)
		.map(|n| Body {
			address: u64::from(n) + 1,
			id: 1,
			coords: [f64::from(n), 0.0, 0.0],
			seen_days_ago: Some(1),
			// The nearest 60 were populated after the scan.
			population: if n < 60 {
				Some(1)
			} else {
				[None, Some(0)][n as usize % 2]
			},
			..Body::default()
		})
		.collect();
	insert(&mut db, &bodies).await?;
	// The system can also be missing, or its population malformed.
	sqlx::raw_sql(
		"DELETE FROM edda_galaxy.entity WHERE key='61';
		 UPDATE edda_galaxy.entity SET data=data||'{\"population\":\"many\"}' WHERE key='63';
		 UPDATE edda_galaxy.entity SET data=data||'{\"population\":1e400}' WHERE key='64'",
	)
	.execute(&mut db)
	.await?;
	let query = json!({"kind":"first_footfall","limit":5});
	let result = search(&mut db, &query, [0.0; 3]).await?;
	assert_eq!(ids(&result), [(61, 1), (62, 1), (63, 1), (65, 1), (66, 1)]);
	let facts = |field: &str| -> Vec<Value> {
		let rows = result["results"].as_array().unwrap();
		rows.iter().map(|row| row[field].clone()).collect()
	};
	assert_eq!(
		json!(facts("system_population")),
		json!([null, 0, null, null, 0])
	);
	assert_eq!(facts("system_name")[0], Value::Null);
	// The other kinds have no such rule.
	let query = json!({"kind":"value","limit":1});
	assert_eq!(ids(&search(&mut db, &query, [0.0; 3]).await?), [(1, 1)]);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL extreme exploration values proof"]
async fn wild_values_and_future_clocks_fail_no_query() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let bodies: Vec<_> = (1..=9)
		.map(|address| Body {
			address,
			id: 1,
			arrival: Some(1.0),
			seen_days_ago: Some(1),
			value: i64::MAX,
			landable_signal: Some(true),
			count: Some(1),
			gravity: Some(0.1),
			..Body::default()
		})
		.collect();
	insert(&mut db, &bodies).await?;
	for (table, clock) in [
		("body_value", "observed_at"),
		("body_signal", "counts_at"),
		("body_footfall", "observed_at"),
	] {
		for (address, change) in [
			(1, "x=1.7e308, z=-1.7e308".to_owned()),
			(2, "y=-1.7e308".into()),
			(3, "y='NaN'".into()),
			(4, "x='Infinity'".into()),
			(5, "distance_to_arrival_ls='NaN'".into()),
			(6, "distance_to_arrival_ls='-Infinity'".into()),
			(7, format!("{clock}='infinity'")),
			(8, format!("{clock}=now()+'1 hour'")),
			(9, format!("{clock}=now()+'2 min'")),
		] {
			sqlx::raw_sql(&format!(
				"UPDATE edda_galaxy.{table} SET {change} WHERE system_address='{address}'"
			))
			.execute(&mut db)
			.await?;
		}
	}
	sqlx::raw_sql(
		"UPDATE edda_galaxy.body_signal SET gravity_g='NaN' WHERE system_address='5';
		 UPDATE edda_galaxy.body_signal SET signal_counts='{\"biological\":1e400}' WHERE system_address='6';
		 UPDATE edda_galaxy.body_signal SET genuses='{Odd,NULL}' WHERE system_address='6'",
	)
	.execute(&mut db)
	.await?;
	for kind in KINDS {
		let query = json!({"kind":kind,"radius_ly":100_000});
		let result = search(&mut db, &query, [0.0; 3]).await?;
		assert_eq!(ids(&result), [5, 6, 7, 8, 9].map(|n| (n, 1)), "{kind}");
		let rows = result["results"].as_array().unwrap();
		assert!(rows[0]["distance_to_arrival_ls"].is_null());
		assert!(rows[1]["distance_to_arrival_ls"].is_null());
		assert!(rows[2]["observed_at"].is_null());
		assert!(rows[3]["observed_at"].is_string());
		assert!(rows[3]["observation_age_seconds"].is_null(), "{kind}");
		assert_eq!(rows[4]["observation_age_seconds"], 0, "only skew");
		let near = json!({"kind":kind,"max_arrival_ls":1});
		assert_eq!(
			ids(&search(&mut db, &near, [0.0; 3]).await?),
			[7, 8, 9].map(|n| (n, 1))
		);
		let recent = json!({"kind":kind,"max_age_seconds":60});
		assert_eq!(ids(&search(&mut db, &recent, [0.0; 3]).await?), [(9, 1)]);
		let remote = search(&mut db, &query, [1e7, 1e7, -1e7]).await?;
		assert_eq!(ids(&remote), []);
	}
	assert!(
		search(&mut db, &json!({"kind":"value"}), [f64::NAN, 0.0, 0.0])
			.await
			.is_err()
	);
	let unknown = json!({"kind":"biology","genus":"Strattum"});
	assert!(search(&mut db, &unknown, [0.0; 3]).await.is_err());
	sqlx::query("SET edda.galaxy_layout='tiered-v1'")
		.execute(&mut db)
		.await?;
	let tiered = search(&mut db, &json!({"kind":"value"}), [0.0; 3]).await;
	assert!(
		tiered
			.unwrap_err()
			.to_string()
			.contains("legacy galaxy layout")
	);
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL missing exploration tables proof"]
async fn a_missing_or_unreadable_table_fails_only_its_own_kind() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let body = Body {
		address: 1,
		id: 1,
		seen_days_ago: Some(1),
		landable_signal: Some(true),
		count: Some(1),
		..Body::default()
	};
	insert(&mut db, &[body]).await?;
	sqlx::query("CREATE ROLE exploration_reader")
		.execute(&mut db)
		.await?;
	grant_reader(&mut db, "exploration_reader").await?;
	let tables = ["body_value", "body_signal", "body_footfall"];
	for (broken, table) in tables.into_iter().enumerate() {
		for breakage in [
			format!("REVOKE SELECT ON edda_galaxy.{table} FROM exploration_reader"),
			format!("DROP INDEX edda_galaxy.galaxy_{table}_xz"),
			format!("DROP TABLE edda_galaxy.{table}"),
		] {
			let mut tx = db.begin().await?;
			sqlx::raw_sql(&format!("{breakage}; SET LOCAL ROLE exploration_reader"))
				.execute(&mut *tx)
				.await?;
			for (position, kind) in KINDS.into_iter().enumerate() {
				let result = search(&mut tx, &json!({"kind":kind}), [0.0; 3]).await;
				if position == broken {
					let error = format!("{:#}", result.unwrap_err());
					assert!(
						error.contains("requires") && error.contains(table),
						"{error}"
					);
				} else {
					assert_eq!(ids(&result?), [(1, 1)], "{kind} after {breakage}");
				}
			}
			// Landability then comes from body reports alone.
			if table == "body_signal" && !breakage.starts_with("DROP INDEX") {
				let query = json!({"kind":"value","landable_only":true});
				let result = search(&mut tx, &query, [0.0; 3]).await?;
				assert_eq!(ids(&result), []);
				assert!(
					result["limitations"]
						.to_string()
						.contains("signals are unavailable")
				);
			}
			tx.rollback().await?;
		}
	}
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL exploration search lock proof"]
async fn slow_details_leave_the_results_without_names() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	let body = Body {
		address: 1,
		id: 1,
		count: Some(1),
		landable_report: Some(true),
		..Body::default()
	};
	insert(&mut db, &[body]).await?;
	let mut other = database.connect().await?;
	let mut lock = other.begin().await?;
	sqlx::query("LOCK TABLE edda_galaxy.entity IN ACCESS EXCLUSIVE MODE")
		.execute(&mut *lock)
		.await?;
	// A lock timeout would hide the statement timeout that bounds a slow disk.
	sqlx::query("SET lock_timeout=0").execute(&mut db).await?;
	let result = search(&mut db, &json!({"kind":"biology"}), [0.0; 3]).await?;
	assert_eq!(ids(&result), [(1, 1)]);
	assert_eq!(result["search_complete"], true);
	for field in ["system_name", "body_name"] {
		assert_eq!(result["results"][0].get(field), Some(&Value::Null));
	}
	assert!(
		result["limitations"]
			.to_string()
			.contains("could not be read in time")
	);
	lock.rollback().await?;
	let result = search(&mut db, &json!({"kind":"biology"}), [0.0; 3]).await?;
	assert_eq!(result["results"][0]["body_name"], "System 1 1");
	pg.stop().await?;
	Ok(())
}

async fn plan(db: &mut PgConnection, input: &Value) -> Result<String> {
	let query: ExplorationQuery = serde_json::from_value(input.clone())?;
	let declare = Source::of(query.kind).sql(true);
	let (_, select) = declare.split_once("CURSOR FOR").unwrap();
	let explain = format!("EXPLAIN {select}");
	let mut tx = crate::nearest::begin(db, 2000).await?;
	let rows = bind(&explain, &query, [0.0; 3], Utc::now())?
		.fetch_all(&mut *tx)
		.await?;
	tx.rollback().await?;
	let lines: Vec<String> = rows
		.iter()
		.map(|row| sqlx::Row::try_get(row, 0))
		.collect::<Result<_, _>>()?;
	Ok(lines.join("\n"))
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL exploration search plans"]
async fn each_kind_scans_its_index_in_order_and_probes_per_row() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	insert(&mut db, &random_bodies(&mut Random(3), 3000)).await?;
	for analyzed in [false, true] {
		if analyzed {
			sqlx::query("ANALYZE").execute(&mut db).await?;
		}
		for (query, index) in [
			(
				json!({"kind":"value","landable_only":true}),
				"galaxy_body_value_xz",
			),
			(
				json!({"kind":"biology","genus":"Stratum"}),
				"galaxy_body_signal_xz",
			),
			(json!({"kind":"first_footfall"}), "galaxy_body_footfall_xz"),
		] {
			let plan = plan(&mut db, &query).await?;
			assert!(
				plan.contains(&format!("Index Scan using {index}")),
				"{plan}"
			);
			assert!(plan.contains("Order By:"), "{plan}");
			for relation in ["Sort", "Hash", "Seq Scan", "Bitmap"] {
				assert!(!plan.contains(relation), "{plan}");
			}
			// Without statistics the planner takes the table for a tiny one.
			let probes = analyzed && index != "galaxy_body_signal_xz";
			assert!(
				!probes || plan.contains("Index Scan using entity_pkey"),
				"{plan}"
			);
		}
	}
	// The read of names probes once per returned body.
	let source = Source::of(ExplorationKind::Value);
	let mut rows = [json!({"system_address":"1","body_id":"8"})];
	add_details(&mut db, &source, true, &mut rows).await?;
	assert_eq!(rows[0]["system_name"], "System 1");
	pg.stop().await?;
	Ok(())
}
