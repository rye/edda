#![cfg(unix)]
//! Bodies worth a visit: searches by value, biology and footfall find what a
//! plain reading of the same facts finds.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::Result;
use edd_galaxy_search::{
	AnalyzedGenera, BodyCount, BodyOrder, BodySearch, DEFAULT_TIME, Found, Near, SignalFilter,
	SystemSearch, find_bodies, find_systems,
};
use edd_galaxy_store::install;
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::{Connection as _, PgConnection};
use std::{collections::BTreeSet, sync::Arc};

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
		.filter(|body| body.matches(search) && body.distance(near.center) <= near.radius_ly)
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
			.then(a.distance(near.center).total_cmp(&b.distance(near.center)))
			.then((a.system, a.id).cmp(&(b.system, b.id)))
	});
	found.truncate(near.limit);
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
		let near = Near {
			center: [random.within(100), random.within(60), random.within(100)],
			radius_ly: random.pick(&[0.0, 15.0, 100.0, 750.5]),
			limit: random.pick(&[1, 7, 20, 100]),
		};
		let found = find_bodies(&mut db, &search, &near, 10 * DEFAULT_TIME).await?;
		assert!(found.search_complete, "{search:?}");
		let expected = expected(&bodies, &search, &near);
		assert_eq!(ids(&found), expected, "{search:?} {near:?}");
		found_some += usize::from(!expected.is_empty());

		// The same filters for the bodies of a system.
		if search.order == BodyOrder::Distance && near.radius_ly < 200.0 {
			let systems = SystemSearch {
				bodies: vec![BodyCount {
					like: search.clone(),
					min_count: 1,
				}],
				..SystemSearch::default()
			};
			let all = Near { limit: 100, ..near };
			let found = find_systems(&mut db, &systems, &all, 10 * DEFAULT_TIME).await?;
			let wanted: BTreeSet<_> = bodies
				.iter()
				.filter(|body| {
					body.matches(&search) && body.distance(near.center) <= near.radius_ly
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
	let near = |limit| Near {
		center: [0.0; 3],
		radius_ly: 10.0,
		limit,
	};
	let signal = |name: &str, include_unconfirmed| SignalFilter {
		name: name.into(),
		min_count: None,
		include_unconfirmed,
	};
	let hide = |search: BodySearch| BodySearch {
		hide_completed: true,
		analyzed_genera: Some(Arc::new(analyses())),
		..search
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
		let found = find_bodies(&mut db, &hide(search.clone()), &near(limit), DEFAULT_TIME).await?;
		assert!(found.search_complete, "{search:?}");
		assert_eq!(ids(&found), expected, "{search:?} {limit}");
	}
	// Off by default, and nothing analyzed hides nothing.
	let found = find_bodies(&mut db, &BodySearch::default(), &near(10), DEFAULT_TIME).await?;
	assert_eq!(ids(&found).len(), FINISHED.len());
	let nothing = BodySearch {
		hide_completed: true,
		analyzed_genera: Some(Arc::default()),
		..BodySearch::default()
	};
	let found = find_bodies(&mut db, &nothing, &near(10), DEFAULT_TIME).await?;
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
	let refused = find_systems(&mut db, &systems, &near(10), DEFAULT_TIME).await;
	assert!(refused.unwrap_err().is::<edd_galaxy_search::Refused>());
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
	let near = Near {
		center: [0.; 3],
		radius_ly: 1.,
		limit: 10,
	};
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
			(edd_galaxy_search::Survey::ScannedOnly, strict),
			(edd_galaxy_search::Survey::NoActivityReported, partial),
			(edd_galaxy_search::Survey::Footfall, leads),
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
	let near = Near {
		center: [0.; 3],
		radius_ly: 1.,
		limit: 10,
	};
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
