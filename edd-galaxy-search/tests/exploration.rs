#![cfg(unix)]
//! Bodies worth a visit: searches by value, biology and footfall find what a
//! plain reading of the same facts finds.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::Result;
use edd_galaxy_model::{eddn, names::address_of};
use edd_galaxy_search::{
	AnalyzedGenera, BodyCount, BodyOrder, BodySearch, CatalogState, DEFAULT_TIME, Found, Near,
	ResolvedBodySearch, SignalFilter, Survey, SystemSearch, find_bodies, find_systems,
};
use edd_galaxy_store::{Writer, install};
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection as _, PgConnection};
use std::{collections::BTreeSet, sync::Arc, time::Duration};

const DAY: i32 = 24;
const THIN_AMMONIA: i16 = 9;

#[derive(Clone, Debug, Default)]
struct Body {
	system: i64,
	id: i16,
	at: [f64; 3],
	population: Option<i64>,
	value: Option<i32>,
	arrival: Option<f32>,
	landable: Option<bool>,
	gravity: Option<f32>,
	atmosphere: Option<i16>,
	/// Days since the scan, the count of signals and the genera.
	scanned: Option<i32>,
	counted: Option<i32>,
	mapped: Option<i32>,
	biological: Option<i16>,
	genera: Vec<i16>,
	/// What the newest scan says about footfall, and how many days ago.
	footfall: Option<(bool, i32)>,
	sampled: bool,
}

impl Body {
	fn distance(&self, center: [f64; 3]) -> f64 {
		let [x, y, z] = [0, 1, 2].map(|axis| (self.at[axis] - center[axis]).powi(2));
		(x + y + z).sqrt()
	}

	fn matches(&self, search: &BodySearch) -> bool {
		let recent = |days: Option<i32>| {
			search
				.max_age_hours
				.is_none_or(|hours| days.is_some_and(|days| days * DAY <= hours))
		};
		let at_most = |value: Option<f32>, most: Option<f32>| {
			most.is_none_or(|most| value.is_some_and(|value| value <= most))
		};
		let counted = |least| self.biological.is_some_and(|count| count >= least);
		let signal = |filter: &SignalFilter| match &*filter.name {
			"biological" => match filter.min_count {
				Some(least) => counted(least),
				None => counted(1) || !self.genera.is_empty(),
			},
			"stratum" => {
				self.genera.contains(&120)
					|| (filter.include_unconfirmed && self.genera.is_empty() && counted(1))
			}
			name => panic!("{name}"),
		};
		let newest = [self.counted, self.mapped].into_iter().flatten().min();
		let dated = if search.no_footfall {
			recent(self.footfall.map(|(_, days)| days))
		} else {
			!search.signals.is_empty() || recent(self.scanned)
		};
		dated
			&& (search.signals.is_empty() || recent(newest))
			&& at_most(self.arrival, search.max_arrival_ls)
			&& at_most(self.gravity, search.max_gravity_g)
			&& search
				.landable
				.is_none_or(|wanted| self.landable == Some(wanted))
			&& (search.atmospheres.is_empty() || self.atmosphere == Some(THIN_AMMONIA))
			&& search.signals.iter().all(signal)
			&& (search.order != BodyOrder::Value || self.value.is_some())
			&& search
				.min_value_cr
				.is_none_or(|least| self.value.is_some_and(|value| value >= least))
			&& (!search.no_footfall
				|| (self.landable == Some(true)
					&& self.population.is_none_or(|count| count == 0)
					&& self
						.footfall
						.is_some_and(|(walked, days)| !walked && days <= 180)
					&& !self.sampled))
	}
}

async fn insert(db: &mut PgConnection, bodies: &[Body]) -> Result<()> {
	let rows: Vec<_> = bodies
		.iter()
		.map(|body| {
			json!({
				"system": body.system, "id": body.id, "x": body.at[0], "y": body.at[1], "z": body.at[2],
				"population": body.population, "value": body.value, "arrival": body.arrival,
				"landable": body.landable, "gravity": body.gravity, "atmosphere": body.atmosphere,
				"scanned": body.scanned, "counted": body.counted, "mapped": body.mapped,
				"biological": body.biological, "genera": body.genera,
				"walked": body.footfall.map(|(walked, _)| walked),
				"claimed": body.footfall.map(|(_, days)| days), "sampled": body.sampled,
			})
		})
		.collect();
	sqlx::raw_sql(
		"CREATE TEMP TABLE given (system bigint, id smallint, x real, y real, z real, population bigint,
			value integer, arrival real, landable boolean, gravity real, atmosphere smallint, scanned integer,
			counted integer, mapped integer, biological smallint, genera smallint[], walked boolean,
			claimed integer, sampled boolean);
		CREATE FUNCTION pg_temp.ago(days integer) RETURNS timestamptz LANGUAGE sql AS $$
			SELECT now() - make_interval(hours => 24 * $1) $$",
	)
	.execute(&mut *db)
	.await?;
	sqlx::query("INSERT INTO given SELECT * FROM jsonb_populate_recordset(NULL::given, $1)")
		.bind(Value::from(rows))
		.execute(&mut *db)
		.await?;
	// A minute later, so that a report is not a moment too old for a search.
	sqlx::raw_sql(
		"INSERT INTO galaxy.system (address, x, y, z, population, name)
		SELECT DISTINCT system, x, y, z, population, 'System ' || system FROM given;
		INSERT INTO galaxy.body (system_address, body_id, class, arrival_ls, landable, gravity_g, atmosphere,
			scanned_at, signals_at, genera_at)
		SELECT system, id, 107, arrival, landable, gravity, atmosphere, pg_temp.ago(scanned) + interval '1 min',
			pg_temp.ago(counted) + interval '1 min', pg_temp.ago(mapped) + interval '1 min' FROM given;
		INSERT INTO galaxy.body_value (system_address, x, y, z, value_cr, body_id)
		SELECT system, x, y, z, value, id FROM given WHERE value IS NOT NULL;
		INSERT INTO galaxy.body_signal (system_address, body_id, ring, signal, count)
		SELECT system, id, 0, 1, biological FROM given WHERE biological IS NOT NULL
		UNION ALL SELECT system, id, 0, unnest(genera), NULL FROM given
		UNION ALL SELECT system, id, 0, 2, 3 FROM given;
		INSERT INTO galaxy.body_claim (system_address, observed_at, body_id, footfall)
		SELECT system, pg_temp.ago(claimed) + interval '1 min', id, walked FROM given WHERE walked IS NOT NULL;
		INSERT INTO galaxy.body_organism (system_address, first_observed_at, last_observed_at, body_id, species)
		SELECT system, now(), now(), id, 'example' FROM given WHERE sampled;
		ANALYZE",
	)
	.execute(db)
	.await?;
	Ok(())
}

/// A small deterministic generator, so that a failure comes again.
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

	fn pick<T: Clone>(&mut self, values: &[T]) -> T {
		values[usize::try_from(self.below(values.len() as u64)).unwrap()].clone()
	}

	/// Whole light-years, so that ties are common.
	fn within(&mut self, extent: u32) -> f64 {
		f64::from(u32::try_from(self.below(u64::from(2 * extent + 1))).unwrap()) - f64::from(extent)
	}
}

fn random_bodies(random: &mut Random) -> Vec<Body> {
	let mut bodies = Vec::new();
	for system in 1..=2_500 {
		let extent = random.pick(&[20, 100, 600]);
		let at = [extent, random.pick(&[5, 100, 600]), extent].map(|extent| random.within(extent));
		let population = random.pick(&[None, None, None, Some(0), Some(50)]);
		for id in 8..=8 + i16::try_from(random.below(4)).unwrap() {
			let genera = random.pick(&[vec![], vec![], vec![104], vec![120, 122]]);
			bodies.push(Body {
				system,
				id,
				at,
				population,
				value: random.pick(&[None, None, Some(300_001), Some(800_000), Some(1_400_000)]),
				arrival: random.pick(&[None, Some(0.0), Some(10.5), Some(900.0)]),
				landable: random.pick(&[None, Some(true), Some(true), Some(false)]),
				gravity: random.pick(&[None, Some(0.05), Some(0.3), Some(2.5)]),
				atmosphere: random.pick(&[None, Some(0), Some(THIN_AMMONIA)]),
				scanned: random.pick(&[None, Some(0), Some(9), Some(200)]),
				counted: random.pick(&[None, Some(1), Some(9), Some(200)]),
				mapped: if genera.is_empty() { None } else { Some(5) },
				biological: random.pick(&[None, Some(0), Some(1), Some(2), Some(7)]),
				genera,
				footfall: random.pick(&[
					None,
					Some((false, 0)),
					Some((false, 9)),
					Some((false, 179)),
					Some((false, 181)),
					Some((true, 2)),
				]),
				sampled: random.one_in(6),
			});
		}
	}
	bodies
}

fn random_search(random: &mut Random) -> BodySearch {
	let signal = |name: &str, min_count, include_unconfirmed| SignalFilter {
		name: name.into(),
		min_count,
		include_unconfirmed,
	};
	let mut search = BodySearch::default();
	// Mostly one of the three kinds, and sometimes several at once.
	let kind = random.below(3);
	if kind == 0 || random.one_in(5) {
		search.min_value_cr = random.pick(&[Some(0), Some(0), Some(800_000), Some(1_400_001)]);
		if random.one_in(2) {
			search.order = BodyOrder::Value;
			search.min_value_cr = random.pick(&[None, search.min_value_cr]);
		}
	}
	if kind == 1 || random.one_in(5) {
		search.signals = random.pick(&[
			vec![signal("biological", None, false)],
			vec![signal("biological", Some(2), false)],
			vec![signal("stratum", None, false)],
			vec![signal("stratum", None, true)],
			vec![
				signal("stratum", None, true),
				signal("biological", Some(2), false),
			],
		]);
		if random.one_in(4) {
			search.max_gravity_g = Some(0.3);
		}
		if random.one_in(4) {
			search.atmospheres = vec!["Thin Ammonia".into()];
		}
	}
	search.no_footfall = kind == 2 || random.one_in(5);
	if random.one_in(4) {
		search.max_arrival_ls = random.pick(&[Some(0.0), Some(10.5), Some(1000.0)]);
	}
	if random.one_in(4) {
		search.max_age_hours = random.pick(&[Some(12), Some(10 * DAY), Some(190 * DAY)]);
	}
	if random.one_in(3) {
		search.landable = Some(true);
	}
	search
}

fn ids(found: &Found) -> Vec<(i64, i16)> {
	found
		.rows
		.iter()
		.map(|row| {
			let address = row["system"]["address"].as_str().unwrap();
			let id = i16::try_from(row["body_id"].as_i64().unwrap()).unwrap();
			(address.parse().unwrap(), id)
		})
		.collect()
}

fn expected(bodies: &[Body], search: &BodySearch, near: &Near) -> Vec<(i64, i16)> {
	let mut found: Vec<_> = bodies
		.iter()
		.filter(|body| body.matches(search) && body.distance(near.center()) <= near.radius_ly())
		.collect();
	found.sort_by(|a, b| {
		let value = |body: &Body| {
			if search.order == BodyOrder::Value {
				body.value
			} else {
				None
			}
		};
		value(b)
			.cmp(&value(a))
			.then(
				a.distance(near.center())
					.total_cmp(&b.distance(near.center())),
			)
			.then((a.system, a.id).cmp(&(b.system, b.id)))
	});
	found.truncate(near.limit());
	found.iter().map(|body| (body.system, body.id)).collect()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn every_search_finds_what_a_plain_reading_finds() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let mut db = server.create_database().await?.connect().await?;
	install(&mut db).await?;
	let mut random = Random(0x9e37_79b9_7f4a_7c15);
	let bodies = random_bodies(&mut random);
	insert(&mut db, &bodies).await?;
	let mut found_some = 0;
	for _ in 0..400 {
		let search = random_search(&mut random);
		let near = Near::new(
			[random.within(100), random.within(60), random.within(100)],
			random.pick(&[0.0, 15.0, 100.0, 750.5]),
			random.pick(&[1, 7, 20, 100]),
		)
		.unwrap();
		let found = find_bodies(
			&mut db,
			&ResolvedBodySearch::include_all(&search)?,
			&near,
			10 * DEFAULT_TIME,
		)
		.await?;
		assert!(found.search_complete, "{search:?}");
		let expected = expected(&bodies, &search, &near);
		assert_eq!(ids(&found), expected, "{search:?} {near:?}");
		found_some += usize::from(!expected.is_empty());

		// The same filters for the bodies of a system.
		if search.order == BodyOrder::Distance && near.radius_ly() < 200.0 {
			let systems = SystemSearch {
				bodies: vec![BodyCount {
					like: search.clone(),
					min_count: 1,
				}],
				..SystemSearch::default()
			};
			let all = near.with_limit(100).unwrap();
			let found = find_systems(&mut db, &systems, &all, 10 * DEFAULT_TIME).await?;
			let wanted: BTreeSet<_> = bodies
				.iter()
				.filter(|body| {
					body.matches(&search) && body.distance(near.center()) <= near.radius_ly()
				})
				.map(|body| body.system)
				.collect();
			assert_eq!(found.rows.len(), wanted.len().min(100), "{search:?}");
		}
	}
	assert!(found_some > 150, "only {found_some} searches found a body");
	Ok(())
}

/// A body on a line from the center: system, ID, distance, biological count,
/// genera and value.
type Placed = (i64, i16, f64, Option<i16>, &'static [i16], Option<i32>);

const FINISHED: [Placed; 6] = [
	// Every listed genus analyzed.
	(1, 1, 1.0, Some(2), &[120, 122], Some(1_400_000)),
	// One of two analyzed.
	(1, 2, 1.0, Some(2), &[120, 104], Some(800_000)),
	// Only a count of signals, and an analysis there.
	(2, 1, 3.0, Some(1), &[], Some(1_400_000)),
	// The same genera as 1:1, analyzed on another body of the same system.
	(3, 1, 4.0, Some(2), &[120, 122], Some(1_400_000)),
	// Analyzed in another system with the same body ID.
	(4, 1, 5.0, Some(1), &[120], Some(300_001)),
	// Nothing analyzed.
	(5, 1, 6.0, Some(1), &[120], None),
];

fn analyses() -> AnalyzedGenera {
	AnalyzedGenera {
		bodies: [
			((1, 1), [120, 122].into()),
			((1, 2), [120].into()),
			((2, 1), [120].into()),
			((3, 2), [120, 122].into()),
			((9, 1), [120].into()),
		]
		.into(),
		coverage: Value::Null,
	}
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn finished_bodies_are_left_out_before_the_limit() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let mut db = server.create_database().await?.connect().await?;
	install(&mut db).await?;
	let bodies: Vec<_> = FINISHED
		.iter()
		.map(|&(system, id, distance, biological, genera, value)| Body {
			system,
			id,
			at: [distance, 0.0, 0.0],
			value,
			landable: Some(true),
			scanned: Some(1),
			counted: Some(1),
			mapped: (!genera.is_empty()).then_some(1),
			biological,
			genera: genera.to_vec(),
			..Body::default()
		})
		.collect();
	insert(&mut db, &bodies).await?;
	let near = |limit| Near::new([0.0; 3], 10.0, limit).unwrap();
	let signal = |name: &str, include_unconfirmed| SignalFilter {
		name: name.into(),
		min_count: None,
		include_unconfirmed,
	};
	let hide = |search: BodySearch| {
		ResolvedBodySearch::exclude_analyzed(
			&BodySearch {
				hide_completed: true,
				..search
			},
			Arc::new(analyses()),
		)
	};
	let all = vec![(1, 2), (2, 1), (3, 1), (4, 1), (5, 1)];
	for (search, limit, expected) in [
		(BodySearch::default(), 1, vec![(1, 2)]),
		(BodySearch::default(), 10, all.clone()),
		(
			BodySearch {
				signals: vec![signal("stratum", false)],
				..BodySearch::default()
			},
			2,
			vec![(1, 2), (3, 1)],
		),
		(
			BodySearch {
				signals: vec![signal("stratum", true)],
				..BodySearch::default()
			},
			2,
			vec![(1, 2), (2, 1)],
		),
		(
			BodySearch {
				order: BodyOrder::Value,
				..BodySearch::default()
			},
			2,
			vec![(2, 1), (3, 1)],
		),
		(
			BodySearch {
				min_value_cr: Some(0),
				..BodySearch::default()
			},
			1,
			vec![(1, 2)],
		),
	] {
		let found =
			find_bodies(&mut db, &hide(search.clone())?, &near(limit), DEFAULT_TIME).await?;
		assert!(found.search_complete, "{search:?}");
		assert_eq!(ids(&found), expected, "{search:?} {limit}");
	}
	no_analysis_and_nested_filter_behave_as_before(&mut db, &near(10)).await
}

/// Empty evidence is valid; a nested filter cannot use personal evidence.
async fn no_analysis_and_nested_filter_behave_as_before(
	db: &mut PgConnection,
	near: &Near,
) -> Result<()> {
	// Off by default, and nothing analyzed hides nothing.
	let found = find_bodies(
		db,
		&ResolvedBodySearch::include_all(&BodySearch::default())?,
		near,
		DEFAULT_TIME,
	)
	.await?;
	assert_eq!(ids(&found).len(), FINISHED.len());
	let nothing = ResolvedBodySearch::exclude_analyzed(
		&BodySearch {
			hide_completed: true,
			..BodySearch::default()
		},
		Arc::default(),
	)?;
	let found = find_bodies(db, &nothing, near, DEFAULT_TIME).await?;
	assert_eq!(ids(&found).len(), FINISHED.len());
	// A nested body filter cannot hide finished bodies.
	let systems = SystemSearch {
		bodies: vec![BodyCount {
			like: BodySearch {
				hide_completed: true,
				..BodySearch::default()
			},
			min_count: 1,
		}],
		..SystemSearch::default()
	};
	let refused = find_systems(db, &systems, near, DEFAULT_TIME).await;
	assert!(matches!(
		refused,
		Err(edd_galaxy_search::SearchError::Refused(_))
	));
	Ok(())
}

const SURVEY_FIXTURE: &str = "INSERT INTO galaxy.faction(name) VALUES ('Test Company'), ('Other');
INSERT INTO galaxy.system(address,x,y,z,population,name,body_count,controlling_faction,power,power_state,updated_at) VALUES
	(10,0,0,0,0,'Goal',3,null,null,null,now()),
	(11,14,0,0,100,'Origin',4,1,3,1,now()),
	(12,0,30,0,200,'Support',6,2,3,3,now()),
	(13,5,0,0,50,'Wrong faction',3,2,3,1,now()),
	(14,6,0,0,50,'Wrong power',4,1,4,1,now());
INSERT INTO galaxy.system_faction(system_address,faction_id) VALUES (13,1);
UPDATE galaxy.system SET powers=ARRAY[3]::smallint[] WHERE address=14;
INSERT INTO galaxy.body(system_address,body_id,kind,class,landable,designation,scanned_at) VALUES
	(10,0,2,1,null,'Star',now()),(10,1,3,103,true,'1',now()),(10,2,3,102,false,'2',now());
INSERT INTO galaxy.body_claim(system_address,body_id,mapped,footfall,observed_at) VALUES
	(10,1,false,false,now()),(10,2,false,null,now());
INSERT INTO galaxy.body_value(system_address,x,y,z,value_cr,body_id) VALUES (10,0,0,0,680000,2);
";

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn survey_matches_one_controlled_departure_and_a_separate_support_system() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let mut db = server.create_database().await?.connect().await?;
	install(&mut db).await?;
	sqlx::raw_sql(SURVEY_FIXTURE).execute(&mut db).await?;
	let near = Near::new([0.; 3], 1., 10).unwrap();
	let mut search: SystemSearch = serde_json::from_value(json!({
		"survey":"scanned_only","colonizable":true,"departure_faction":"Test Company",
		"departure_power":"arissa_lavigny_duval","acquisition_power":"arissa_lavigny_duval",
		"bodies":[{"like":{"landable":true,"classes":["rocky"]}}]
	}))?;
	let found = find_systems(&mut db, &search, &near, DEFAULT_TIME).await?;
	assert_eq!(found.rows.len(), 1);
	let row = &found.rows[0];
	assert_eq!(row["departure"]["address"], "11");
	assert_eq!(row["support"]["address"], "12");
	assert_eq!(row["survey"]["nearest_rocky"], "1");
	assert_eq!(row["survey"]["value_cr"], 680_000);
	assert_eq!(row["survey"]["footfalls_within_30_ly"], 1);
	for (sql, strict, partial, leads) in [
		("UPDATE galaxy.system SET x=15 WHERE address=11", 0, 0, 0),
		("UPDATE galaxy.system SET y=30.01 WHERE address=12", 0, 0, 0),
		(
			"UPDATE galaxy.system SET power_state=2 WHERE address=12",
			0,
			0,
			0,
		),
		(
			"UPDATE galaxy.body_claim SET mapped=NULL WHERE body_id=2",
			0,
			1,
			1,
		),
		(
			"UPDATE galaxy.body_claim SET footfall=NULL WHERE body_id=1",
			0,
			1,
			0,
		),
		(
			"UPDATE galaxy.system SET body_count=4 WHERE address=10",
			0,
			1,
			1,
		),
		(
			"UPDATE galaxy.body SET genera_at=now() WHERE body_id=2",
			0,
			0,
			1,
		),
		(
			"UPDATE galaxy.body_claim SET mapped=true WHERE body_id=1",
			0,
			0,
			1,
		),
		(
			"UPDATE galaxy.body_claim SET footfall=true WHERE body_id=1",
			0,
			0,
			0,
		),
		(
			"INSERT INTO galaxy.body_organism VALUES(10,now(),now(),1,1,'sample',null)",
			0,
			0,
			0,
		),
	] {
		// The search commits its own transaction, which only a typed one can contain.
		let mut change = db.begin().await?;
		sqlx::query(sql).execute(&mut *change).await?;
		for (survey, count) in [
			(Survey::ScannedOnly, strict),
			(Survey::NoActivityReported, partial),
			(Survey::Footfall, leads),
		] {
			search.survey = Some(survey);
			let found = find_systems(&mut change, &search, &near, DEFAULT_TIME).await?;
			assert!(found.search_complete);
			assert_eq!(found.rows.len(), count, "{survey:?} {sql}");
		}
		change.rollback().await?;
	}
	Ok(())
}

const CLAIM_PORTS: &str = "INSERT INTO galaxy.station
	(id, system_address, updated_at, docked_at, name, x, y, z, faction_id, allegiance, kind, source, services)
	VALUES (101,13,now(),now(),'Right port',5,0,0,1,2,1,1,'{40}'),
		(102,11,now(),now(),'Other owner',14,0,0,2,2,1,1,'{40}'),
		(103,11,now(),now(),'No contact',14,0,0,1,2,1,1,'{39}'),
		(104,11,now(),now(),'Other allegiance',14,0,0,1,1,1,1,'{40}'),
		(105,11,now(),now(),'Carrier',14,0,0,1,2,8,1,'{40}');
	UPDATE galaxy.body_claim SET footfall=NULL;
	UPDATE galaxy.system SET power_at=now() WHERE address=12;";

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn claim_contact_can_have_a_different_owner_from_its_system() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let mut db = server.create_database().await?.connect().await?;
	install(&mut db).await?;
	sqlx::raw_sql(SURVEY_FIXTURE).execute(&mut db).await?;
	sqlx::raw_sql(CLAIM_PORTS).execute(&mut db).await?;
	let near = Near::new([0.; 3], 1., 10).unwrap();
	let mut search: SystemSearch = serde_json::from_value(json!({
		"claim_faction":"Test Company", "claim_allegiance":"empire",
		"survey":"overview", "colonizable":true, "acquisition_power":"arissa_lavigny_duval"
	}))?;
	let found = find_systems(&mut db, &search, &near, DEFAULT_TIME).await?;
	assert_eq!(found.rows.len(), 1);
	let row = &found.rows[0];
	assert_eq!(row["departure"]["controlling_faction"], "Other");
	assert_eq!(row["departure"]["claim_station"]["id"], "101");
	assert_eq!(row["departure"]["claim_station"]["faction"], "Test Company");
	assert_eq!(row["support"]["address"], "12");
	assert_eq!(row["survey"]["footfalls"], 0);
	search.departure_faction = Some("Test Company".into());
	let found = find_systems(&mut db, &search, &near, DEFAULT_TIME).await?;
	assert!(found.search_complete);
	assert_eq!(found.rows, Vec::<Value>::new());
	Ok(())
}

/// Each system is as many light-years from the center as its address says.
/// Barycenters have kind 1, and belts are rings whose ordinal is above 100.
const CATALOG_FIXTURE: &str = "INSERT INTO galaxy.system(address,x,y,z,population,name,body_count,updated_at) VALUES
	(1,1,0,0,null,'Route only',null,null),
	(2,2,0,0,null,'Carrier on a route',null,null),
	(3,3,0,0,null,'No total',null,now()),
	(4,4,0,0,null,'Zero',0,now()),
	(5,5,0,0,null,'Thirty-seven',37,now() - interval '400 days'),
	(6,6,0,0,null,'Lone star',1,now()),
	(7,7,0,0,50,'Star of three',3,now()),
	(8,8,0,0,null,'Too many',1,now()),
	(9,9,0,0,null,'Zero with a star',0,now()),
	(10,10,0,0,null,'Only signals',2,now()),
	(11,11,0,0,null,'No class',2,now()),
	(12,12,0,0,null,'Counted, nothing known',12,now());
INSERT INTO galaxy.station(id,system_address,updated_at,x,y,z,kind,source,name) VALUES (1,2,now(),2,0,0,8,2,'X0X-X0X');
INSERT INTO galaxy.body(system_address,body_id,kind,class,landable,scanned_at,signals_at) VALUES
	(3,0,2,1,null,now(),null),
	(5,0,2,1,null,now() - interval '400 days',null),(5,1,1,null,null,now(),null),(5,2,1,null,null,null,null),
	(5,3,3,103,true,now() - interval '9 days',null),(5,4,3,103,true,now() - interval '9 days',null),
	(5,5,3,102,false,now() - interval '9 days',null),(5,6,3,null,null,null,now()),(5,7,3,102,null,null,null),
	(6,0,2,1,null,now(),null),
	(7,0,2,1,null,now(),null),(7,1,1,null,null,now(),null),
	(8,0,2,1,null,now(),null),(8,1,3,103,true,now(),null),
	(9,0,2,1,null,now(),null),
	(10,0,2,1,null,now(),null),(10,1,null,null,null,null,now()),
	(11,0,2,1,null,now(),null),(11,1,3,null,null,null,now());
INSERT INTO galaxy.ring(system_address,body_id,ordinal,class,ring_body_id) VALUES
	(5,0,101,1,20),(5,0,102,1,21),(5,5,1,1,22),(5,5,2,1,23),(6,0,101,1,20);
INSERT INTO galaxy.body_claim(system_address,body_id,mapped,footfall,observed_at) VALUES
	(5,3,false,false,now() - interval '9 days'),(5,4,false,true,now() - interval '9 days'),(5,5,true,null,now()),
	(8,1,false,false,now());
";

fn whole_fixture() -> Near {
	Near::new([0.; 3], 20., 100).unwrap()
}

fn addresses(found: &Found) -> Vec<&str> {
	let addresses = found.rows.iter().map(|row| &row["address"]);
	addresses.map(|address| address.as_str().unwrap()).collect()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn every_system_is_in_one_catalog_state() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let mut db = server.create_database().await?.connect().await?;
	install(&mut db).await?;
	sqlx::raw_sql(CATALOG_FIXTURE).execute(&mut db).await?;
	let mut all = Vec::new();
	for (state, name, expected) in [
		(CatalogState::Undated, "undated", vec!["1", "2"]),
		(CatalogState::NoTotal, "no_total", vec!["3"]),
		(CatalogState::ZeroTotal, "zero_total", vec!["4"]),
		(
			CatalogState::MissingBodies,
			"missing_bodies",
			vec!["5", "7", "10", "12"],
		),
		(CatalogState::CountMatches, "count_matches", vec!["6", "11"]),
		(CatalogState::Inconsistent, "inconsistent", vec!["8", "9"]),
	] {
		let search = SystemSearch {
			catalog: vec![state],
			..SystemSearch::default()
		};
		let found = find_systems(&mut db, &search, &whole_fixture(), DEFAULT_TIME).await?;
		assert!(found.search_complete);
		assert_eq!(addresses(&found), expected, "{name}");
		for row in &found.rows {
			assert_eq!(row["catalog"]["state"], name);
			assert_eq!(row["catalog"]["gap"].is_null(), name != "missing_bodies");
		}
		all.push(state);
	}
	let search = SystemSearch {
		catalog: all,
		..SystemSearch::default()
	};
	let found = find_systems(&mut db, &search, &whole_fixture(), DEFAULT_TIME).await?;
	assert_eq!(found.rows.len(), 12);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn reported_totals_are_compared_with_stars_and_planets_only() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let mut db = server.create_database().await?.connect().await?;
	install(&mut db).await?;
	sqlx::raw_sql(CATALOG_FIXTURE).execute(&mut db).await?;
	let search: SystemSearch = serde_json::from_value(json!({"catalog": ["undated", "no_total",
		"zero_total", "missing_bodies", "count_matches", "inconsistent"]}))?;
	let found = find_systems(&mut db, &search, &whole_fixture(), DEFAULT_TIME).await?;
	for (address, expected) in [
		// Two barycenters, two belts and two rings are in none of these numbers.
		(
			5,
			json!({"reported_total": 37, "cataloged": 6, "stars": 1, "planets": 5, "gap": 31,
				"no_record_at_least": 31, "lacking_detail": 2, "unknown_kind": 0, "route_only": false,
				"unmapped": 2, "footfalls": 1}),
		),
		// A star without planets, with everything known and with something missing.
		// Reports of footfall mean nothing where people live.
		(6, json!({"stars": 1, "planets": 0, "lacking_detail": 0})),
		(
			7,
			json!({"stars": 1, "planets": 0, "gap": 2, "footfalls": null}),
		),
		// Somebody recorded the second body, but not what it is.
		(
			10,
			json!({"cataloged": 1, "gap": 1, "no_record_at_least": 0, "unknown_kind": 1}),
		),
		// The planet is known and lacks its class, so nothing is missing.
		(
			11,
			json!({"cataloged": 2, "gap": null, "lacking_detail": 1, "unknown_kind": 0}),
		),
		(
			12,
			json!({"cataloged": 0, "gap": 12, "newest_scan_at": null}),
		),
		(9, json!({"reported_total": 0, "cataloged": 1, "gap": null})),
		(
			1,
			json!({"route_only": true, "reported_total": null, "cataloged": 0}),
		),
		// Somebody docked at a carrier there, which can be elsewhere by now.
		(2, json!({"route_only": false})),
	] {
		let catalog = &found.rows[address - 1]["catalog"];
		for (key, value) in expected.as_object().unwrap() {
			assert_eq!(&catalog[key], value, "{address} {key}");
		}
	}
	let ages: bool = sqlx::query_scalar(
		"SELECT ($1::jsonb->>'newest_scan_at')::timestamptz BETWEEN now() - interval '10 days' AND now() - interval '8 days'
			AND ($1::jsonb->>'oldest_scan_at')::timestamptz < now() - interval '399 days'
			AND ($1::jsonb->>'oldest_claim_at')::timestamptz < now() - interval '8 days'",
	)
	.bind(&found.rows[4]["catalog"])
	.fetch_one(&mut db)
	.await?;
	assert!(ages);
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn catalog_states_leave_other_filters_and_the_survey_alone() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let mut db = server.create_database().await?.connect().await?;
	install(&mut db).await?;
	sqlx::raw_sql(CATALOG_FIXTURE).execute(&mut db).await?;
	// The survey still needs a classified planet and leaves inhabited systems out.
	for (survey, expected) in [
		(Survey::Overview, vec!["5", "8"]),
		(Survey::Footfall, vec!["5", "8"]),
		(Survey::NoActivityReported, vec!["8"]),
		(Survey::ScannedOnly, vec![]),
	] {
		let search = SystemSearch {
			survey: Some(survey),
			..SystemSearch::default()
		};
		let found = find_systems(&mut db, &search, &whole_fixture(), DEFAULT_TIME).await?;
		assert_eq!(addresses(&found), expected, "{survey:?}");
		assert!(found.rows.iter().all(|row| row.get("catalog").is_none()));
	}
	let gaps = json!(["undated", "no_total", "missing_bodies"]);
	for (filter, expected) in [
		(
			json!({"catalog": gaps}),
			vec!["1", "2", "3", "5", "7", "10", "12"],
		),
		(json!({"catalog": gaps, "min_age_hours": 24}), vec!["5"]),
		(json!({"catalog": gaps, "min_population": 1}), vec!["7"]),
		(json!({"catalog": gaps, "name_prefix": "star"}), vec!["7"]),
		(json!({"catalog": gaps, "survey": "overview"}), vec!["5"]),
	] {
		let search: SystemSearch = serde_json::from_value(filter.clone())?;
		let found = find_systems(&mut db, &search, &whole_fixture(), DEFAULT_TIME).await?;
		assert_eq!(addresses(&found), expected, "{filter}");
		for row in &found.rows {
			assert!(row["catalog"].is_object());
			// Both say the same about the leads of a system.
			if let Some(survey) = row.get("survey") {
				assert_eq!(survey["unmapped"], row["catalog"]["unmapped"]);
				assert_eq!(survey["footfalls"], row["catalog"]["footfalls"]);
			}
		}
	}
	// The nearest come first, and a search without time does not claim that there
	// is nothing.
	let search: SystemSearch = serde_json::from_value(json!({"catalog": gaps}))?;
	let two = whole_fixture().with_limit(2).unwrap();
	let found = find_systems(&mut db, &search, &two, DEFAULT_TIME).await?;
	assert_eq!(addresses(&found), ["1", "2"]);
	let found = find_systems(&mut db, &search, &whole_fixture(), Duration::ZERO).await?;
	assert!(!found.search_complete && found.rows.is_empty());
	assert!(found.searched_radius_ly < whole_fixture().radius_ly());
	Ok(())
}

const COUNTED: &str = "Col 359 Sector IL-V c3-9";
const PLOTTED: &str = "Col 359 Sector IL-V c3-10";
const PLACE: [f64; 3] = [-251.25, 130.75, 294.6875];

/// A message about [`COUNTED`] as a collector sends it.
fn message(schema: &str, fields: &Value) -> eddn::Message {
	let mut message = json!({"timestamp": "2026-01-02T00:00:00Z", "StarSystem": COUNTED,
		"SystemAddress": address_of(COUNTED).unwrap().to_i64(), "StarPos": PLACE});
	let all = message.as_object_mut().unwrap();
	all.extend(fields.as_object().unwrap().clone());
	if schema == "navroute/1" {
		all.retain(|field, _| matches!(&**field, "timestamp" | "Route"));
	}
	let envelope = json!({"$schemaRef": format!("https://eddn.edcd.io/schemas/{schema}"),
		"header": {"gameversion": "4.5.0.0", "uploaderID": "example"}, "message": message});
	eddn::read(envelope.to_string().as_bytes()).unwrap()
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn messages_about_belts_barycenters_and_routes_leave_the_right_gap() -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let database = server.create_database().await?;
	let mut db = database.connect().await?;
	install(&mut db).await?;
	let mut writer = Writer::new(database.connect().await?).await?;
	let ring = |name: &str| {
		json!([{"Name": format!("{COUNTED}{name}"), "RingClass": "eRingClass_Icy",
			"MassMT": 5.0, "InnerRad": 2000.0, "OuterRad": 3000.0}])
	};
	let messages = [
		(
			"fssdiscoveryscan/1",
			json!({"BodyCount": 4, "NonBodyCount": 9}),
		),
		(
			"journal/1",
			json!({"event": "Scan", "BodyID": 0, "BodyName": COUNTED, "StarType": "K",
				"StellarMass": 0.7, "Rings": ring(" A Belt")}),
		),
		(
			"journal/1",
			json!({"event": "Scan", "BodyID": 5, "BodyName": format!("{COUNTED} A Belt Cluster 1"),
				"Parents": [{"Ring": 4}, {"Star": 0}]}),
		),
		(
			"journal/1",
			json!({"event": "Scan", "BodyID": 2, "BodyName": format!("{COUNTED} 1"),
				"Parents": [{"Null": 1}, {"Star": 0}], "PlanetClass": "Rocky body", "MassEM": 0.5,
				"Landable": true, "Rings": ring(" 1 A Ring")}),
		),
		(
			"fssbodysignals/1",
			json!({"BodyID": 3, "BodyName": format!("{COUNTED} 2"),
				"Signals": [{"Type": "$SAA_SignalType_Biological;", "Count": 1}]}),
		),
		(
			"navroute/1",
			json!({"Route": [{"StarSystem": PLOTTED, "StarPos": PLACE, "StarClass": "K",
				"SystemAddress": address_of(PLOTTED).unwrap().to_i64()}]}),
		),
	];
	let messages = messages.map(|(schema, fields)| message(schema, &fields));
	writer.messages(messages.into()).await?;
	let search: SystemSearch =
		serde_json::from_value(json!({"catalog": ["undated", "missing_bodies"]}))?;
	let near = Near::new(PLACE, 1., 10).unwrap();
	let found = find_systems(&mut db, &search, &near, DEFAULT_TIME).await?;
	assert_eq!(found.rows.len(), 2);
	let row = |name: &str| found.rows.iter().find(|row| row["name"] == name).unwrap();
	// The star and the planet are cataloged. The belt cluster, the barycenter and
	// the ring are not bodies, and nobody said what the body with signals is.
	for (key, value) in [
		("reported_total", 4),
		("stars", 1),
		("planets", 1),
		("gap", 2),
		("unknown_kind", 1),
		("no_record_at_least", 1),
	] {
		assert_eq!(row(COUNTED)["catalog"][key], value, "{key}");
	}
	let plotted = row(PLOTTED);
	assert_eq!(plotted["catalog"]["state"], "undated");
	assert_eq!(plotted["catalog"]["route_only"], true);
	assert!(plotted["updated_at"].is_null());
	Ok(())
}
