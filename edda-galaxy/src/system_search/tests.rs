use super::{ACCESS_PATH, AccessPath, Cutoffs, SystemSearchBudget, find_system};
use crate::{migrate, migrate_online, migration::undo_drop, nearest::beyond};
use anyhow::Result;
use chrono::{SecondsFormat, TimeDelta, Utc};
use edda_domain::query::SystemQuery;
use edda_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::time::{Duration, Instant};

const DAY: i64 = 86_400;

#[derive(Clone, Debug, Default)]
struct System {
	address: u64,
	name: String,
	coords: [f64; 3],
	star: Option<&'static str>,
	bodies: Option<u32>,
	population: Option<u64>,
	allegiance: Option<&'static str>,
	seen_days_ago: Option<i64>,
}

impl System {
	fn data(&self) -> Value {
		let mut data = json!({"name": self.name, "coords": self.coords});
		for (field, value) in [
			("mainStarClass", json!(self.star)),
			("bodyCount", json!(self.bodies)),
			("population", json!(self.population)),
			("allegiance", json!(self.allegiance)),
		] {
			if !value.is_null() {
				data[field] = value;
			}
		}
		data
	}

	fn provenance(&self) -> Value {
		let time = self
			.seen_days_ago
			.map_or(crate::UNKNOWN_SPANSH_TIME.to_owned(), |days| {
				(Utc::now() - TimeDelta::days(days)).to_rfc3339_opts(SecondsFormat::Nanos, true)
			});
		// The name carries the newest clock; coordinates keep an older one.
		json!({"v": [[crate::UNKNOWN_SPANSH_TIME, "hash", "source"], [time, "hash", "source"]],
			"x": {"name": 1}})
	}

	fn matches(&self, query: &SystemQuery) -> bool {
		let age = self.seen_days_ago.map(|days| days * DAY);
		let family = |class: &str| {
			class
				.chars()
				.take_while(char::is_ascii_alphabetic)
				.collect::<String>()
		};
		query.name_prefix.as_ref().is_none_or(|prefix| {
			self.name
				.to_lowercase()
				.starts_with(&prefix.trim().to_lowercase())
		}) && (query.star_classes.is_empty()
			|| self
				.star
				.is_some_and(|class| query.star_classes.contains(&family(class))))
			&& (query.allegiances.is_empty()
				|| self.allegiance.is_some_and(|value| {
					query
						.allegiances
						.iter()
						.any(|wanted| wanted.eq_ignore_ascii_case(value))
				}))
			&& query
				.min_population
				.is_none_or(|n| self.population.is_some_and(|p| p >= n))
			&& query
				.max_population
				.is_none_or(|n| self.population.is_some_and(|p| p <= n))
			&& query
				.min_bodies
				.is_none_or(|n| self.bodies.is_some_and(|b| b >= n))
			&& query
				.max_bodies
				.is_none_or(|n| self.bodies.is_some_and(|b| b <= n))
			&& query
				.max_age_seconds
				.is_none_or(|n| age.is_some_and(|age| (0..=n.cast_signed()).contains(&age)))
			&& query
				.min_age_seconds
				.is_none_or(|n| age.is_some_and(|age| age >= n.cast_signed()))
	}

	fn distance(&self, center: [f64; 3]) -> f64 {
		let [x, y, z] = [0, 1, 2].map(|axis| self.coords[axis] - center[axis]);
		(x * x + y * y + z * z).sqrt()
	}
}

async fn insert(db: &mut PgConnection, systems: &[System]) -> Result<()> {
	sqlx::query(
		"INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance)
		 SELECT 'live','system',key,data,provenance
		 FROM unnest($1::text[],$2::jsonb[],$3::jsonb[]) AS rows(key,data,provenance)",
	)
	.bind(
		systems
			.iter()
			.map(|s| s.address.to_string())
			.collect::<Vec<_>>(),
	)
	.bind(systems.iter().map(System::data).collect::<Vec<_>>())
	.bind(systems.iter().map(System::provenance).collect::<Vec<_>>())
	.execute(&mut *db)
	.await?;
	sqlx::query("ANALYZE edda_galaxy.entity")
		.execute(db)
		.await?;
	Ok(())
}

async fn search(db: &mut PgConnection, query: &Value, center: [f64; 3]) -> Result<Value> {
	find_system(
		db,
		&serde_json::from_value(query.clone())?,
		center,
		SystemSearchBudget::default(),
	)
	.await
}

fn addresses(value: &Value) -> Vec<u64> {
	value["results"]
		.as_array()
		.unwrap()
		.iter()
		.map(|row| row["system_address"].as_str().unwrap().parse().unwrap())
		.collect()
}

/// The exact nearest matches, by distance and then by address.
fn reference(systems: &[System], query: &SystemQuery, center: [f64; 3]) -> Vec<(f64, u64)> {
	let mut rows: Vec<_> = systems
		.iter()
		.filter(|s| s.matches(query))
		.map(|s| (s.distance(center), s.address))
		.filter(|(distance, _)| query.radius().is_none_or(|radius| *distance <= radius))
		.collect();
	rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
	rows.truncate(query.limit as usize);
	rows
}

fn expected(systems: &[System], query: &SystemQuery, center: [f64; 3]) -> Vec<u64> {
	reference(systems, query, center)
		.into_iter()
		.map(|(_, address)| address)
		.collect()
}

async fn drop_search_indexes(db: &mut PgConnection) -> Result<()> {
	undo_drop(db).await?;
	sqlx::raw_sql(
		"DROP INDEX edda_galaxy.galaxy_system_settled_xz, edda_galaxy.galaxy_system_described_xz;
		 DELETE FROM edda_galaxy.migration WHERE version=62",
	)
	.execute(db)
	.await?;
	Ok(())
}

fn named_systems() -> Vec<System> {
	let system = |address, name: &str, x| System {
		address,
		name: name.into(),
		coords: [x, 0.0, 0.0],
		..System::default()
	};
	vec![
		System {
			star: Some("K5"),
			bodies: Some(12),
			population: Some(5_000_000),
			allegiance: Some("Federation"),
			seen_days_ago: Some(1),
			..system(1, "Alpha One", 1.0)
		},
		System {
			star: Some("N0"),
			bodies: Some(3),
			population: Some(0),
			allegiance: Some(""),
			seen_days_ago: Some(400),
			..system(2, "Alpha Two", 2.0)
		},
		// Allied but unpopulated, as for systems held by ancient races.
		System {
			population: Some(0),
			allegiance: Some("Guardian"),
			seen_days_ago: Some(30),
			..system(3, "ALPHA%three", 3.0)
		},
		System {
			star: Some("DAZ2"),
			..system(4, "Beta_Four", 4.0)
		},
		// Every value but the name and position is unknown.
		system(5, "Beta Five", 5.0),
		System {
			bodies: Some(40),
			seen_days_ago: Some(2),
			..system(6, "Gamma Six", 6.0)
		},
		System {
			star: Some("K0"),
			population: Some(900),
			allegiance: Some("Empire"),
			seen_days_ago: Some(90),
			..system(u64::MAX, "Gamma Seven", 7.0)
		},
	]
}

async fn insert_named_systems(db: &mut PgConnection) -> Result<()> {
	insert(db, &named_systems()).await?;
	// Other worlds, other kinds and systems without a position never match.
	sqlx::query(
		"INSERT INTO edda_galaxy.entity(world,kind,key,data) VALUES
		 ('legacy','system','90','{\"name\":\"Alpha Legacy\",\"coords\":[0,0,0],\"population\":9}'),
		 ('live','station','91','{\"name\":\"Alpha Station\",\"coords\":[0,0,0],\"population\":9}'),
		 ('live','system','92','{\"name\":\"Alpha Lost\",\"population\":9}'),
		 ('live','system','93','{\"name\":\"Malformed\",\"coords\":[0,0,0],\"population\":\"9\",\"bodyCount\":true}')",
	)
	.execute(db)
	.await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL system search proof"]
async fn cutoffs_apply_alone_and_combined_and_exclude_unknown_values() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	insert_named_systems(&mut db).await?;
	let cases = [
		(json!({}), vec![93, 1, 2, 3, 4, 5, 6, u64::MAX]),
		(json!({"star_classes":["K"]}), vec![1, u64::MAX]),
		(json!({"star_classes":["N","DAZ"]}), vec![2, 4]),
		(json!({"star_classes":["D"]}), vec![]),
		(json!({"min_population":0}), vec![1, 2, 3, u64::MAX]),
		(json!({"min_population":901}), vec![1]),
		(json!({"max_population":900}), vec![2, 3, u64::MAX]),
		(json!({"max_population":0}), vec![2, 3]),
		(
			json!({"allegiances":["federation"," EMPIRE "]}),
			vec![1, u64::MAX],
		),
		(json!({"allegiances":["Guardian"]}), vec![3]),
		(json!({"min_bodies":12}), vec![1, 6]),
		(json!({"max_bodies":12}), vec![1, 2]),
		(json!({"min_bodies":4,"max_bodies":39}), vec![1]),
		(json!({"max_age_seconds":3 * DAY}), vec![1, 6]),
		(json!({"min_age_seconds":60 * DAY}), vec![2, u64::MAX]),
		(
			json!({"min_age_seconds":DAY / 2,"max_age_seconds":100 * DAY}),
			vec![1, 3, 6, u64::MAX],
		),
		(json!({"name_prefix":"aLpHa "}), vec![1, 2, 3]),
		(json!({"name_prefix":"alpha t"}), vec![2]),
		(json!({"name_prefix":"Alpha%"}), vec![3]),
		(json!({"name_prefix":"Beta_"}), vec![4]),
		(json!({"name_prefix":"Absent"}), vec![]),
		(
			json!({"name_prefix":"Gamma","radius_ly":6.5,"star_classes":["K"]}),
			vec![],
		),
		(
			json!({"star_classes":["K","N"],"min_population":100,"allegiances":["Empire","Federation"],
				"min_age_seconds":2 * DAY,"name_prefix":"g"}),
			vec![u64::MAX],
		),
		(json!({"radius_ly":3,"limit":2}), vec![93, 1]),
		(json!({"radius_ly":0}), vec![93]),
	];
	for indexed in [true, false] {
		if !indexed {
			drop_search_indexes(&mut db).await?;
		}
		for (query, ids) in &cases {
			let result = search(&mut db, query, [0.0; 3]).await?;
			assert_eq!(&addresses(&result), ids, "{query}");
			assert_eq!(result["search_complete"], true, "{query}");
			assert_eq!(
				result["searched_radius_ly"].is_null(),
				query.get("name_prefix").is_some() && query.get("radius_ly").is_none(),
				"{query}"
			);
		}
	}
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL system search row proof"]
async fn rows_report_unknown_values_as_null_and_invalid_requests_fail() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	insert_named_systems(&mut db).await?;
	let rows = search(&mut db, &json!({"name_prefix":"Alpha"}), [1.0, 2.0, 0.0]).await?;
	let first = &rows["results"][0];
	assert_eq!(first["system_address"], "1");
	assert_eq!(first["system_name"], "Alpha One");
	assert_eq!(first["coords"], json!([1.0, 0.0, 0.0]));
	assert_eq!(first["distance_ly"], 2.0);
	assert_eq!(first["main_star_class"], "K5");
	assert_eq!(first["body_count"], 12);
	assert_eq!(first["population"], 5_000_000);
	assert_eq!(first["allegiance"], "Federation");
	let age = first["observation_age_seconds"].as_i64().unwrap();
	assert!((DAY..DAY + 600).contains(&age), "{age}");
	assert!(first["observed_at"].as_str().unwrap().ends_with('Z'));
	// An empty allegiance is an observation of none, and year 1 is no clock.
	assert!(rows["results"][1]["allegiance"].is_null());
	assert_eq!(rows["results"][1]["population"], 0);
	let unknown = search(&mut db, &json!({"name_prefix":"Beta Five"}), [0.0; 3]).await?;
	for field in [
		"main_star_class",
		"body_count",
		"population",
		"allegiance",
		"observed_at",
		"observation_age_seconds",
	] {
		assert!(unknown["results"][0][field].is_null(), "{field}");
		assert!(unknown["results"][0].get(field).is_some(), "{field}");
	}
	let malformed = search(&mut db, &json!({"name_prefix":"Malformed"}), [0.0; 3]).await?;
	assert!(malformed["results"][0]["population"].is_null());
	assert!(malformed["results"][0]["body_count"].is_null());
	// A clock in the far future has no age and does not count as seen lately.
	insert(
		&mut db,
		&[System {
			address: 94,
			name: "Future".into(),
			seen_days_ago: Some(-60_000),
			..System::default()
		}],
	)
	.await?;
	let future = search(&mut db, &json!({"name_prefix":"Future"}), [0.0; 3]).await?;
	assert!(future["results"][0]["observed_at"].is_string());
	assert!(future["results"][0]["observation_age_seconds"].is_null());
	for cutoff in ["max_age_seconds", "min_age_seconds"] {
		let query = json!({"name_prefix":"Future",cutoff:DAY});
		assert_eq!(
			addresses(&search(&mut db, &query, [0.0; 3]).await?),
			[0_u64; 0]
		);
	}

	// A clock slightly ahead is only skew.
	sqlx::query(
		"UPDATE edda_galaxy.entity SET provenance=jsonb_build_object('x','{}'::jsonb,'v',
			jsonb_build_array(jsonb_build_array(to_char((now()+'2 min') AT TIME ZONE 'UTC',
				'YYYY-MM-DD\"T\"HH24:MI:SS.US\"000Z\"'),'hash','source')))
		 WHERE key='94'",
	)
	.execute(&mut db)
	.await?;
	let skewed = search(
		&mut db,
		&json!({"name_prefix":"Future","max_age_seconds":60}),
		[0.0; 3],
	)
	.await?;
	assert_eq!(skewed["results"][0]["observation_age_seconds"], 0);

	for invalid in [
		json!({"min_population":2,"max_population":1}),
		json!({"star_classes":["k"]}),
	] {
		assert!(search(&mut db, &invalid, [0.0; 3]).await.is_err());
	}
	assert!(
		search(&mut db, &json!({}), [f64::NAN, 0.0, 0.0])
			.await
			.is_err()
	);
	sqlx::query("SET edda.galaxy_layout='tiered-v1'")
		.execute(&mut db)
		.await?;
	assert!(search(&mut db, &json!({}), [0.0; 3]).await.is_err());
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL distant and malformed system search proof"]
async fn names_are_found_at_any_distance_and_wild_values_fail_no_query() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	insert(
		&mut db,
		&[
			System {
				address: 1,
				name: "Distant Port".into(),
				coords: [-9530.5, -910.0, 19808.0],
				..System::default()
			},
			System {
				address: 2,
				name: "Nearby".into(),
				star: Some("G2"),
				population: Some(1),
				..System::default()
			},
		],
	)
	.await?;
	// Finite coordinates can be large enough to overflow a distance, and JSON
	// numbers can exceed every numeric type that could hold them.
	sqlx::query(
		"INSERT INTO edda_galaxy.entity(world,kind,key,data) VALUES
		 ('live','system','3','{\"name\":\"Distant Wild\",\"coords\":[1.7e308,0,1.7e308],\"population\":7,\"mainStarClass\":\"G1\"}'),
		 ('live','system','4','{\"name\":\"Distant Height\",\"coords\":[0,-1.7e308,0],\"population\":7,\"mainStarClass\":\"G1\"}'),
		 ('live','system','5','{\"name\":\"Nearby Crowd\",\"coords\":[0,0,0],\"population\":1e400,\"bodyCount\":-1e400}')",
	)
	.execute(&mut db)
	.await?;
	for indexed in [true, false] {
		if !indexed {
			// Leave names to the nearest-first scan.
			sqlx::query("DROP INDEX edda_galaxy.galaxy_system_prefix")
				.execute(&mut db)
				.await?;
		}
		let named = search(&mut db, &json!({"name_prefix":"distant"}), [0.0; 3]).await?;
		assert_eq!(addresses(&named), [1]);
		assert!(named["results"][0]["distance_ly"].as_f64().unwrap() > 21_000.0);
		assert_eq!(named["search_complete"], true);
		assert!(named["searched_radius_ly"].is_null());
		let bounded = json!({"name_prefix":"distant","radius_ly":100});
		let bounded = search(&mut db, &bounded, [0.0; 3]).await?;
		assert_eq!(addresses(&bounded), [0_u64; 0]);
		assert_eq!(bounded["searched_radius_ly"], 100.0);
	}
	for (query, ids) in [
		(json!({"radius_ly":100_000}), vec![2, 5, 1]),
		(json!({"radius_ly":100_000,"star_classes":["G"]}), vec![2]),
		(json!({"radius_ly":100_000,"min_population":1}), vec![2]),
		(json!({"radius_ly":100_000,"max_bodies":9}), vec![]),
	] {
		let result = search(&mut db, &query, [0.0; 3]).await?;
		assert_eq!(addresses(&result), ids, "{query}");
		let remote = search(&mut db, &query, [1e7, 1e7, -1e7]).await?;
		assert_eq!(addresses(&remote), [0_u64; 0], "{query}");
		assert_eq!(remote["search_complete"], true, "{query}");
	}
	let crowd = search(&mut db, &json!({"name_prefix":"Nearby C"}), [0.0; 3]).await?;
	assert!(crowd["results"][0]["population"].is_null());
	assert!(crowd["results"][0]["body_count"].is_null());
	pg.stop().await?;
	Ok(())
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

fn random_systems(random: &mut Random, count: u64) -> Vec<System> {
	(1..=count)
		.map(|address| {
			let extent = random.pick(&[20, 100, 1000]);
			// Many systems lie far above or below the search plane.
			let height = random.pick(&[5, 100, 5000]);
			System {
				address,
				name: format!("{} {address}", random.pick(&["Col 285", "Synuefe", "HIP"])),
				coords: [
					random.coordinate(extent),
					random.coordinate(height),
					random.coordinate(extent),
				],
				star: random
					.one_in(4)
					.then(|| random.pick(&["K1", "M8", "N0", "DA5", "TTS0", "T9"])),
				bodies: random
					.one_in(5)
					.then(|| u32::try_from(random.below(60)).unwrap()),
				population: random
					.one_in(6)
					.then(|| random.pick(&[0, 0, 50, 1_000_000])),
				allegiance: random
					.one_in(8)
					.then(|| random.pick(&["", "Empire", "Federation", "Guardian"])),
				seen_days_ago: (!random.one_in(5))
					.then(|| i64::try_from(random.below(1000)).unwrap()),
			}
		})
		.collect()
}

fn random_query(random: &mut Random) -> Value {
	let mut query = json!({
		"radius_ly": random.pick(&[0.0, 15.0, 100.0, 750.5, 100_000.0]),
		"limit": random.pick(&[1, 7, 20, 100]),
	});
	if random.one_in(3) {
		query["star_classes"] = json!([random.pick(&["K", "M", "N"]), random.pick(&["DA", "TTS"])]);
	}
	if random.one_in(4) {
		query["min_population"] = json!(random.pick(&[0, 1, 1000]));
	}
	if random.one_in(5) {
		query["max_population"] = json!(random.pick(&[1000, 2_000_000]));
	}
	if random.one_in(6) {
		query["allegiances"] = json!([random.pick(&["empire", "Federation", "Guardian"])]);
	}
	if random.one_in(5) {
		query["min_bodies"] = json!(random.below(30));
	}
	if random.one_in(5) {
		query["max_bodies"] = json!(30 + random.below(30));
	}
	// Half days keep the fixture clocks away from the cutoffs.
	if random.one_in(5) {
		query["min_age_seconds"] = json!(DAY / 2 + DAY * random.pick(&[0, 100, 400]));
	}
	if random.one_in(5) {
		query["max_age_seconds"] = json!(DAY / 2 + DAY * random.pick(&[400, 700]));
	}
	if random.one_in(6) {
		query["name_prefix"] = json!(random.pick(&["col 285 1", "HIP", "SYNUEFE 7"]));
		if random.one_in(2) {
			query.as_object_mut().unwrap().remove("radius_ly");
		}
	}
	query
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL randomized system search proof"]
async fn results_equal_a_brute_force_reference() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let mut random = Random(0x9e37_79b9_7f4a_7c15);
	let systems = random_systems(&mut random, 6000);
	insert(&mut db, &systems).await?;
	for indexed in [true, false] {
		if !indexed {
			drop_search_indexes(&mut db).await?;
		}
		let mut matched = 0;
		for _ in 0..150 {
			let input = random_query(&mut random);
			let query: SystemQuery = serde_json::from_value(input.clone())?;
			let center = [
				random.coordinate(100),
				random.pick(&[0.0, 60.0, -4000.0]),
				random.coordinate(100),
			];
			let result = search(&mut db, &input, center).await?;
			assert_eq!(result["search_complete"], true, "{input}");
			assert_eq!(
				addresses(&result),
				expected(&systems, &query, center),
				"{input} near {center:?}"
			);
			matched += usize::from(!addresses(&result).is_empty());
		}
		assert!(matched > 60, "only {matched} searches found a system");
	}
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL system search budget proof"]
async fn an_exhausted_budget_returns_an_exact_partial_answer() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let systems = random_systems(&mut Random(7), 4000);
	insert(&mut db, &systems).await?;
	let center = [3.0, 10.0, -4.0];
	for input in [
		json!({"radius_ly":5000,"limit":100,"max_age_seconds":100 * DAY}),
		json!({"radius_ly":5000,"limit":100,"star_classes":["N"]}),
		// Shared by too many systems to read by name.
		json!({"radius_ly":5000,"limit":100,"name_prefix":"HIP"}),
	] {
		for budget in [
			SystemSearchBudget {
				visits: 500,
				names: 500,
				..SystemSearchBudget::default()
			},
			SystemSearchBudget {
				time: Duration::ZERO,
				names: 500,
				..SystemSearchBudget::default()
			},
		] {
			let mut query: SystemQuery = serde_json::from_value(input.clone())?;
			let result = find_system(&mut db, &query, center, budget).await?;
			assert_eq!(result["search_complete"], false, "{input}");
			let reached = result["searched_radius_ly"].as_f64().unwrap();
			assert!(reached > 0.0 && reached < 5000.0, "{input}: {reached}");
			query.radius_ly = Some(reached);
			let exact: Vec<_> = reference(&systems, &query, center)
				.into_iter()
				.filter(|(distance, _)| beyond(reached, *distance))
				.map(|(_, address)| address)
				.collect();
			assert!(!exact.is_empty() || budget.time.is_zero(), "{input}");
			assert_eq!(addresses(&result), exact, "{input}");
			assert!(result["limitations"].to_string().contains("work budget"));
		}
	}

	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL system search timeout proof"]
async fn a_statement_timeout_keeps_the_batches_already_read() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let mut systems = random_systems(&mut Random(11), 2000);
	// Distinct populations identify the system that stalls.
	for (system, population) in systems.iter_mut().zip(1..) {
		system.population = Some(population);
	}
	insert(&mut db, &systems).await?;
	let center = [3.0, 10.0, -4.0];
	let mut by_plane: Vec<_> = systems
		.iter()
		.map(|s| {
			(
				(s.coords[0] - center[0]).hypot(s.coords[2] - center[2]),
				s.population.unwrap(),
			)
		})
		.collect();
	by_plane.sort_by(|a, b| a.0.total_cmp(&b.0));
	// The shadowing function stalls the batch that reads one system.
	let stall_at = async |db: &mut PgConnection, population: u64| -> Result<()> {
		sqlx::raw_sql(&format!(
			"CREATE OR REPLACE FUNCTION public.lower(value text) RETURNS text LANGUAGE plpgsql AS $$
			 BEGIN
				IF value = 'Stalling' THEN PERFORM pg_sleep(30); END IF;
				RETURN pg_catalog.lower(value);
			 END $$;
			 UPDATE edda_galaxy.entity SET data=data||'{{\"allegiance\":\"Stalling\"}}'
			 WHERE data->'population' = '{population}';
			 SET search_path=public,pg_catalog;
			 SET statement_timeout='400ms'"
		))
		.execute(db)
		.await?;
		Ok(())
	};
	let input = json!({"radius_ly":5000,"limit":100,"min_population":1,"allegiances":["empire"]});
	let query: SystemQuery = serde_json::from_value(input)?;
	stall_at(&mut db, by_plane[600].1).await?;
	let budget = SystemSearchBudget::default();
	let started = Instant::now();
	let result = find_system(&mut db, &query, center, budget).await?;
	assert!(started.elapsed() < Duration::from_secs(5));
	assert_eq!(result["search_complete"], false);
	let reached = result["searched_radius_ly"].as_f64().unwrap();
	assert!(reached > 0.0 && reached <= by_plane[600].0, "{reached}");
	let exact: Vec<_> = reference(&systems, &query, center)
		.into_iter()
		.filter(|(distance, _)| beyond(reached, *distance))
		.map(|(_, address)| address)
		.collect();
	assert_eq!(addresses(&result), exact);
	// The connection stays usable, and its settings are untouched.
	assert_eq!(
		sqlx::query_scalar::<_, String>("SHOW statement_timeout")
			.fetch_one(&mut db)
			.await?,
		"400ms"
	);
	assert_eq!(
		sqlx::query_scalar::<_, String>("SHOW enable_seqscan")
			.fetch_one(&mut db)
			.await?,
		"on"
	);
	// With nothing read, the timeout is an error.
	stall_at(&mut db, by_plane[10].1).await?;
	let error = find_system(&mut db, &query, center, budget)
		.await
		.unwrap_err();
	assert!(super::timed_out(
		error.downcast_ref::<sqlx::Error>().unwrap()
	));
	pg.stop().await?;
	Ok(())
}

async fn plan(db: &mut PgConnection, path: AccessPath, input: Value) -> Result<String> {
	let query: SystemQuery = serde_json::from_value(input)?;
	let cutoffs = Cutoffs::new(&query, [0.0; 3], Utc::now())?;
	let sql = path.sql();
	let (_, select) = sql.split_once("CURSOR FOR").unwrap();
	let explain = format!("EXPLAIN {select}");
	let mut tx = db.begin().await?;
	sqlx::raw_sql(
		"SET LOCAL enable_seqscan=off; SET LOCAL enable_bitmapscan=off; SET LOCAL enable_sort=off",
	)
	.execute(&mut *tx)
	.await?;
	let rows = cutoffs.bind(&explain).fetch_all(&mut *tx).await?;
	tx.rollback().await?;
	let lines: Vec<String> = rows
		.iter()
		.map(|row| sqlx::Row::try_get(row, 0))
		.collect::<Result<_, _>>()?;
	Ok(lines.join("\n"))
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL system search plans"]
async fn each_access_path_scans_its_own_index_in_order() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	let mut systems = random_systems(&mut Random(99), 6000);
	// Known attributes are rare in the live store.
	for system in systems.iter_mut().filter(|s| s.address % 20 != 0) {
		system.star = None;
		system.bodies = None;
		system.population = None;
		system.allegiance = None;
	}
	insert(&mut db, &systems).await?;
	for (path, input) in [
		(AccessPath::Every, json!({"max_age_seconds":DAY})),
		(AccessPath::Described, json!({"star_classes":["K"]})),
		(AccessPath::Described, json!({"max_bodies":4})),
		(AccessPath::Described, json!({"max_population":0})),
		(AccessPath::Settled, json!({"min_population":1})),
		(
			AccessPath::Settled,
			json!({"allegiances":["Empire"],"star_classes":["K"]}),
		),
	] {
		assert_eq!(
			AccessPath::nearest(&serde_json::from_value(input.clone())?),
			path,
			"{input}"
		);
		let plan = plan(&mut db, path, input).await?;
		assert!(
			plan.contains(&format!("Index Scan using {} on entity", path.index())),
			"{plan}"
		);
		assert!(
			plan.contains("Order By:") && !plan.contains("Sort"),
			"{plan}"
		);
	}
	let by_name = plan(&mut db, AccessPath::Name, json!({"name_prefix":"HIP 1"})).await?;
	assert!(
		by_name.contains("Index Scan using galaxy_system_prefix on entity"),
		"{by_name}"
	);
	assert!(
		by_name.contains("Index Cond: ((lower((data ->> 'name'::text)) ~>=~ 'hip 1'::text)"),
		"{by_name}"
	);
	assert!(super::SEARCH.contains(ACCESS_PATH));

	// Without the index for a cutoff the search still answers, and says so.
	let query = json!({"star_classes":["K"],"radius_ly":1000});
	let before = search(&mut db, &query, [0.0; 3]).await?;
	assert!(!before["limitations"].to_string().contains("not installed"));
	sqlx::query(
		"UPDATE pg_index SET indisvalid=false WHERE indexrelid='edda_galaxy.galaxy_system_described_xz'::regclass",
	)
	.execute(&mut db)
	.await?;
	let after = search(&mut db, &query, [0.0; 3]).await?;
	assert!(after["limitations"].to_string().contains("not installed"));
	assert_eq!(addresses(&before), addresses(&after));
	assert_ne!(addresses(&after), [0_u64; 0]);
	// A missing name index leaves the prefix to the nearest-first scan.
	sqlx::query("DROP INDEX edda_galaxy.galaxy_system_prefix")
		.execute(&mut db)
		.await?;
	let query = json!({"name_prefix":"HIP 1"});
	let named = search(&mut db, &query, [0.0; 3]).await?;
	assert_eq!(
		addresses(&named),
		expected(&systems, &serde_json::from_value(query)?, [0.0; 3])
	);
	assert!(named["searched_radius_ly"].is_null());
	// Without any nearest-first index a search would sort the whole store.
	sqlx::query("DROP INDEX edda_galaxy.galaxy_system_xz")
		.execute(&mut db)
		.await?;
	let error = search(&mut db, &json!({}), [0.0; 3]).await.unwrap_err();
	assert!(error.to_string().contains("galaxy_system_xz"), "{error}");
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL recovery of the system search indexes"]
async fn search_index_migration_resumes_and_refuses_untracked_indexes() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate_online(&mut db).await?;
	insert(&mut db, &named_systems()).await?;

	// An upgraded store before 0062 starts, then resumes a build that an open
	// snapshot canceled.
	drop_search_indexes(&mut db).await?;
	migrate(&mut db).await?;
	let mut old = database.connect().await?;
	let mut snapshot = old.begin().await?;
	sqlx::raw_sql(
		"SET TRANSACTION ISOLATION LEVEL REPEATABLE READ; SELECT count(*) FROM edda_galaxy.entity",
	)
	.execute(&mut *snapshot)
	.await?;
	let error = migrate_online(&mut db).await.unwrap_err();
	assert!(format!("{error:#}").contains("lock timeout"), "{error:#}");
	snapshot.rollback().await?;
	let query = json!({"star_classes":["K"]});
	assert_eq!(
		addresses(&search(&mut db, &query, [0.0; 3]).await?),
		[1, u64::MAX],
		"an invalid index is not used"
	);
	migrate(&mut db).await?;
	migrate_online(&mut db).await?;

	// A valid first index survives the rebuild of an invalid second one.
	undo_drop(&mut db).await?;
	sqlx::raw_sql(
		"UPDATE pg_index SET indisvalid=false WHERE indexrelid='edda_galaxy.galaxy_system_described_xz'::regclass;
		 UPDATE edda_galaxy.migration
		 SET shape=jsonb_build_object('pending',(SELECT shape FROM edda_galaxy.migration WHERE version=50))
		 WHERE version=62",
	)
	.execute(&mut db)
	.await?;
	let oids = "SELECT 'edda_galaxy.galaxy_system_settled_xz'::regclass::oid::bigint,
		'edda_galaxy.galaxy_system_described_xz'::regclass::oid::bigint";
	let before: (i64, i64) = sqlx::query_as(oids).fetch_one(&mut db).await?;
	migrate_online(&mut db).await?;
	let after: (i64, i64) = sqlx::query_as(oids).fetch_one(&mut db).await?;
	assert_eq!(before.0, after.0);
	assert_ne!(before.1, after.1);
	undo_drop(&mut db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("DELETE FROM edda_galaxy.migration WHERE version=62")
		.execute(&mut *tx)
		.await?;
	let error = format!("{:#}", migrate(&mut tx).await.unwrap_err());
	assert!(
		error.contains("galaxy schema drift"),
		"untracked indexes must be refused: {error}"
	);
	tx.rollback().await?;

	// The documented rollback leaves a store that migrates again.
	drop_search_indexes(&mut db).await?;
	migrate_online(&mut db).await?;
	pg.stop().await?;
	Ok(())
}

#[tokio::test]
#[ignore = "explicit release-build synthetic system search index cost measurement"]
async fn system_search_index_cost() -> Result<()> {
	const ROWS: i64 = 131_072;
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate_online(&mut db).await?;
	sqlx::query("SET statement_timeout='60s'")
		.execute(&mut db)
		.await?;
	drop_search_indexes(&mut db).await?;
	// Shares and row widths follow a sample of a galaxy-wide store: 2.7% have
	// a star class or body count, and 0.02% a population.
	sqlx::query(
		"INSERT INTO edda_galaxy.entity(world,kind,key,data,provenance)
		 SELECT 'live','system',(n*7919)::text,
			jsonb_build_object('name','Fixture Sector AB-C d' || n,
				'coords',jsonb_build_array((random()*80000-40000)::real,(random()*2000-1000)::real,(random()*80000-15000)::real))
			|| CASE WHEN n%37=0 THEN jsonb_build_object('mainStarClass','M' || n%10) ELSE '{}' END
			|| CASE WHEN n%166=0 THEN jsonb_build_object('bodyCount',n%50) ELSE '{}' END
			|| CASE WHEN n%5000=0 THEN jsonb_build_object('population',n%3*1000,'allegiance','Independent') ELSE '{}' END,
			jsonb_build_object('x','{}'::jsonb,'v',jsonb_build_array(jsonb_build_array(
				'2025-01-02T00:00:00.000000000Z',sha256(n::text::bytea)::text,sha256('source')::text)))
		 FROM generate_series(1::bigint,$1) n",
	)
	.bind(ROWS)
	.execute(&mut db)
	.await?;
	sqlx::query("VACUUM ANALYZE edda_galaxy.entity")
		.execute(&mut db)
		.await?;
	let started = Instant::now();
	migrate_online(&mut db).await?;
	let seconds = started.elapsed().as_secs_f64();
	let sizes: Vec<(String, i64, f32)> = sqlx::query_as(
		"SELECT relname::text,pg_relation_size(oid),reltuples FROM pg_class
		 WHERE relname IN ('entity','galaxy_system_xz','galaxy_system_settled_xz','galaxy_system_described_xz')
			AND relnamespace='edda_galaxy'::regnamespace ORDER BY relname",
	)
	.fetch_all(&mut db)
	.await?;
	println!("rows={ROWS} build_seconds={seconds:.3} relation_bytes_tuples={sizes:?}");
	for query in [
		json!({"star_classes":["M"],"min_bodies":10,"radius_ly":100_000}),
		json!({"min_population":1500,"radius_ly":100_000}),
		json!({"max_age_seconds":60,"radius_ly":100_000}),
	] {
		let started = Instant::now();
		let result = search(&mut db, &query, [0.0; 3]).await?;
		println!(
			"{query} rows={} complete={} searched_ly={} ms={}",
			addresses(&result).len(),
			result["search_complete"],
			result["searched_radius_ly"],
			started.elapsed().as_millis()
		);
	}
	pg.stop().await?;
	Ok(())
}
