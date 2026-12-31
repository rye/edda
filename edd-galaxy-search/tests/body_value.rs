#![cfg(unix)]
//! The most valuable bodies of a wide radius: the way down the index of the values
//! finds what a plain reading of the same facts finds, and so does the walk.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::Result;
use edd_galaxy_search::{
	BodyOrder, BodySearch, DEFAULT_TIME, Found, Near, SignalFilter, find_bodies,
	measure::{Meter, Stop, Strategy, Work},
};
use edd_galaxy_store::install;
use edd_test_support::IsolatedPostgres;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::time::{Duration, Instant};

const VALUE_INDEX: &str = include_str!("../sql/body_value_best.sql");
const EARTHLIKE: i16 = 106;
const WATER: i16 = 107;
/// Long enough for a debug build on a busy computer.
const LONG: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Default)]
struct Body {
	system: i64,
	id: i16,
	at: [f64; 3],
	class: Option<i16>,
	landable: Option<bool>,
	gravity: Option<f32>,
	/// Biological signals, if anybody reported signals.
	biological: Option<i16>,
	value: Option<i32>,
}

impl Body {
	fn distance(&self, center: [f64; 3]) -> f64 {
		let [x, y, z] = [0, 1, 2].map(|axis| (self.at[axis] - center[axis]).powi(2));
		(x + y + z).sqrt()
	}

	fn matches(&self, search: &BodySearch) -> bool {
		let class = match self.class {
			Some(EARTHLIKE) => "earthlike_world",
			Some(WATER) => "water_world",
			_ => "",
		};
		(self.class.is_some() || self.biological.is_some())
			&& (search.classes.is_empty() || search.classes.iter().any(|one| one == class))
			&& search
				.landable
				.is_none_or(|wanted| self.landable == Some(wanted))
			&& search
				.max_gravity_g
				.is_none_or(|most| self.gravity.is_some_and(|gravity| gravity <= most))
			&& search.signals.iter().all(|signal| {
				self.biological
					.is_some_and(|count| count >= signal.min_count.unwrap())
			})
			&& self
				.value
				.is_some_and(|value| search.min_value_cr.is_none_or(|least| value >= least))
	}
}

async fn insert(db: &mut PgConnection, bodies: &[Body]) -> Result<()> {
	let rows: Vec<_> = bodies
		.iter()
		.map(|body| {
			json!({
				"system": body.system, "id": body.id, "x": body.at[0], "y": body.at[1], "z": body.at[2],
				"class": body.class, "landable": body.landable, "gravity": body.gravity,
				"biological": body.biological, "value": body.value,
			})
		})
		.collect();
	sqlx::raw_sql(
		"CREATE TEMP TABLE given (system bigint, id smallint, x real, y real, z real, class smallint,
			landable boolean, gravity real, biological smallint, value integer)",
	)
	.execute(&mut *db)
	.await?;
	sqlx::query("INSERT INTO given SELECT * FROM jsonb_populate_recordset(NULL::given, $1)")
		.bind(Value::from(rows))
		.execute(&mut *db)
		.await?;
	sqlx::raw_sql(
		"INSERT INTO galaxy.system (address, x, y, z, name)
		SELECT DISTINCT system, x, y, z, 'System ' || system FROM given;
		INSERT INTO galaxy.body (system_address, body_id, class, landable, gravity_g, signals_at)
		SELECT system, id, class, landable, gravity, CASE WHEN biological IS NOT NULL THEN now() END FROM given;
		INSERT INTO galaxy.body_signal (system_address, body_id, ring, signal, count)
		SELECT system, id, 0, 1, biological FROM given WHERE biological IS NOT NULL;
		INSERT INTO galaxy.body_value (system_address, x, y, z, value_cr, body_id)
		SELECT system, x, y, z, value, id FROM given WHERE value IS NOT NULL",
	)
	.execute(&mut *db)
	.await?;
	sqlx::raw_sql("VACUUM ANALYZE").execute(db).await?;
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

	fn pick<T: Clone>(&mut self, values: &[T]) -> T {
		values[usize::try_from(self.below(values.len() as u64)).unwrap()].clone()
	}

	/// Whole light-years, so that ties are common.
	fn within(&mut self, extent: u32) -> f64 {
		f64::from(u32::try_from(self.below(u64::from(2 * extent + 1))).unwrap()) - f64::from(extent)
	}

	fn bodies(&mut self, systems: i64, extent: u32, height: u32) -> Vec<Body> {
		let mut bodies = Vec::new();
		for system in 1..=systems {
			let at = [extent, height, extent].map(|extent| self.within(extent));
			for id in 1..=1 + i16::try_from(self.below(3)).unwrap() {
				bodies.push(Body {
					system,
					id,
					at,
					class: self.pick(&[None, Some(EARTHLIKE), Some(WATER), Some(WATER)]),
					landable: self.pick(&[None, Some(false), Some(false), Some(true)]),
					gravity: self.pick(&[None, Some(0.05), Some(0.3), Some(2.5)]),
					biological: self.pick(&[None, None, Some(0), Some(1), Some(7)]),
					value: self.pick(&[None, Some(300_001), Some(800_000), Some(1_400_000)]),
				});
			}
		}
		bodies
	}

	fn search(&mut self) -> BodySearch {
		BodySearch {
			classes: self.pick(&[
				vec![],
				vec![],
				vec!["earthlike_world".into()],
				vec!["earthlike_world".into(), "water_world".into()],
				// Nothing in the fixtures is one.
				vec!["ammonia_world".into()],
			]),
			landable: self.pick(&[None, None, Some(true), Some(false)]),
			max_gravity_g: self.pick(&[None, None, Some(0.3), Some(0.01)]),
			signals: self.pick(&[
				vec![],
				vec![],
				vec![SignalFilter {
					name: "biological".into(),
					min_count: Some(7),
					include_unconfirmed: false,
				}],
			]),
			min_value_cr: self.pick(&[None, None, Some(0), Some(800_000), Some(1_400_001)]),
			order: BodyOrder::Value,
			..BodySearch::default()
		}
	}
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
		(b.value.cmp(&a.value))
			.then(
				a.distance(near.center())
					.total_cmp(&b.distance(near.center())),
			)
			.then((a.system, a.id).cmp(&(b.system, b.id)))
	});
	found.truncate(near.limit());
	found.iter().map(|body| (body.system, body.id)).collect()
}

async fn measured(
	db: &mut PgConnection,
	search: &BodySearch,
	near: &Near,
	time: Duration,
) -> Result<(Found, Work)> {
	let meter = Meter::default();
	let found = meter
		.scope(find_bodies(
			db,
			&edd_galaxy_search::ResolvedBodySearch::include_all(search)?,
			near,
			time,
		))
		.await?;
	Ok((found, meter.work()))
}

fn strategies(work: &Work) -> Vec<Strategy> {
	work.strategies.iter().copied().collect()
}

/// Change only the disposable fixture's own index.
async fn use_index(db: &mut PgConnection, enabled: bool) -> Result<()> {
	sqlx::raw_sql(if enabled {
		VALUE_INDEX
	} else {
		"DROP INDEX IF EXISTS galaxy.body_value_best"
	})
	.execute(db)
	.await?;
	Ok(())
}

fn by_value() -> BodySearch {
	BodySearch {
		order: BodyOrder::Value,
		..BodySearch::default()
	}
}

fn near(radius_ly: f64, limit: usize) -> Near {
	Near::new([0.0; 3], radius_ly, limit).unwrap()
}

/// Compares both ways with the plain reading, for many searches.
async fn compare(seed: u64, bodies: &[Body], centers: u32) -> Result<()> {
	let server = IsolatedPostgres::start().await?;
	let mut db = server.create_database().await?.connect().await?;
	install(&mut db).await?;
	insert(&mut db, bodies).await?;
	sqlx::raw_sql(VALUE_INDEX).execute(&mut db).await?;
	let mut random = Random(seed);
	let (mut some, mut none) = (0, 0);
	let mut comparisons = Vec::new();
	for round in 0..240 {
		let search = random.search();
		let near = Near::new(
			[
				random.within(centers),
				random.within(60),
				random.within(centers),
			],
			random.pick(&[500.0, 750.5, 1_500.0, 5_000.0, 10_000.0, 100_000.0]),
			random.pick(&[1, 7, 20, 100]),
		)
		.unwrap();
		let wanted = expected(bodies, &search, &near);
		let (found, work) = measured(&mut db, &search, &near, LONG).await?;
		assert_eq!(ids(&found), wanted, "{search:?} {near:?}");
		assert!(found.search_complete);
		assert!((found.searched_radius_ly - near.radius_ly()).abs() < f64::EPSILON);
		assert_eq!(strategies(&work), [Strategy::WholeFirst]);
		assert_eq!((work.shells, work.stop()), (0, Some(Stop::WholeRadius)));
		*(if wanted.is_empty() {
			&mut none
		} else {
			&mut some
		}) += 1;
		// The way without the index, which takes long for the widest.
		if round % 4 == 0 && near.radius_ly() < 2_000.0 {
			comparisons.push((search, near, found.rows));
		}
	}
	assert!(some > 60 && none > 20, "{some} with rows, {none} without");
	sqlx::raw_sql("SELECT pg_stat_force_next_flush()")
		.execute(&mut db)
		.await?;
	let scans: i64 = sqlx::query_scalar(
		"SELECT idx_scan FROM pg_stat_user_indexes WHERE indexrelname = 'body_value_best'",
	)
	.fetch_one(&mut db)
	.await?;
	assert!(scans > 100, "the index was used only {scans} times");
	use_index(&mut db, false).await?;
	for (search, near, rows) in comparisons {
		let (walked, work) = measured(&mut db, &search, &near, LONG).await?;
		assert_eq!(strategies(&work), [Strategy::Walk]);
		assert!(walked.search_complete);
		assert_eq!(walked.rows, rows, "{search:?} {near:?}");
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn wide_searches_of_a_dense_region_find_the_best() -> Result<()> {
	let bodies = Random(0x9e37_79b9_7f4a_7c15).bodies(6_000, 500, 60);
	compare(0x2545_f491_4f6c_dd1d, &bodies, 300).await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn wide_searches_of_a_sparse_galaxy_find_the_best() -> Result<()> {
	let bodies = Random(0xd1b5_4a32_d192_ed03).bodies(1_500, 12_000, 900);
	compare(0x9e6c_63d0_876a_3f6b, &bodies, 9_000).await
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn the_edge_of_the_radius_and_ties_are_exact() -> Result<()> {
	let body = |system, id, at, value| Body {
		system,
		id,
		at,
		class: Some(WATER),
		value: Some(value),
		..Body::default()
	};
	let bodies = [
		body(1, 1, [9_000.0, 0.0, 4_300.0], 4_000_000),
		// 5,000 light-years away, and a little more.
		body(2, 1, [3_000.0, 4_000.0, 0.0], 3_000_000),
		body(3, 1, [3_000.0, 4_000.0, 1.0], 3_500_000),
		// Equal values: the nearer one first, then the lower address and ID.
		body(9, 2, [0.0, 0.0, 10.0], 2_000_000),
		body(9, 1, [0.0, 0.0, 10.0], 2_000_000),
		body(8, 5, [0.0, 10.0, 0.0], 2_000_000),
		body(7, 1, [0.0, 0.0, 11.0], 2_000_000),
		body(6, 1, [0.0, 0.0, 1.0], 1_000_000),
		// Worth the most, but nobody knows what it is, or what it is worth.
		Body {
			class: None,
			..body(5, 1, [0.0, 0.0, 2.0], 9_000_000)
		},
		Body {
			value: None,
			..body(4, 1, [0.0, 0.0, 3.0], 0)
		},
	];
	let server = IsolatedPostgres::start().await?;
	let mut db = server.create_database().await?.connect().await?;
	install(&mut db).await?;
	insert(&mut db, &bodies).await?;
	sqlx::raw_sql(VALUE_INDEX).execute(&mut db).await?;
	let tied = [(8, 5), (9, 1), (9, 2), (7, 1), (6, 1)];
	for (radius, first) in [
		(500.0, &[][..]),
		(4_999.999, &[]),
		(5_000.0, &[(2, 1)]),
		(5_001.0, &[(3, 1), (2, 1)]),
		(9_974.0, &[(3, 1), (2, 1)]),
		(9_975.0, &[(1, 1), (3, 1), (2, 1)]),
	] {
		let all: Vec<_> = first.iter().chain(&tied).copied().collect();
		for limit in 1..=all.len() + 1 {
			let (found, work) = measured(&mut db, &by_value(), &near(radius, limit), LONG).await?;
			assert_eq!(ids(&found), all[..limit.min(all.len())], "{radius} {limit}");
			assert_eq!(strategies(&work), [Strategy::WholeFirst]);
		}
	}
	Ok(())
}

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn only_wide_searches_by_value_with_the_index_change() -> Result<()> {
	let bodies = Random(0x1234_5678_9abc_def1).bodies(500, 600, 60);
	let server = IsolatedPostgres::start().await?;
	let mut db = server.create_database().await?.connect().await?;
	install(&mut db).await?;
	insert(&mut db, &bodies).await?;
	let wide = near(600.0, 5);
	let rows = expected(&bodies, &by_value(), &wide);

	// Missing, unrelated, wrong key, partial, then an actual failed build.
	for definition in [
		"",
		"ON galaxy.system (address)",
		"ON galaxy.body_value (x)",
		"ON galaxy.body_value (value_cr) WHERE value_cr > 800000",
		"UNIQUE",
	] {
		if definition == "UNIQUE" {
			let error = sqlx::raw_sql(
				"CREATE UNIQUE INDEX CONCURRENTLY body_value_best ON galaxy.body_value \
				(value_cr)",
			)
			.execute(&mut db)
			.await
			.unwrap_err();
			assert!(
				error
					.as_database_error()
					.is_some_and(sqlx::error::DatabaseError::is_unique_violation)
			);
		} else if !definition.is_empty() {
			sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
				"CREATE INDEX body_value_best {definition}"
			)))
			.execute(&mut db)
			.await?;
		}
		let (found, work) = measured(&mut db, &by_value(), &wide, LONG).await?;
		assert_eq!(strategies(&work), [Strategy::Walk]);
		assert_eq!(work.statements, work.shells + 1, "one looks for the index");
		assert!(found.search_complete);
		assert_eq!(ids(&found), rows);
		use_index(&mut db, false).await?;
	}
	use_index(&mut db, true).await?;
	let (found, work) = measured(&mut db, &by_value(), &wide, LONG).await?;
	assert_eq!((work.statements, work.shells), (2, 0));
	assert_eq!(ids(&found), rows);

	// A local search walks, and doesn't look for the index.
	let local = near(499.0, 5);
	let (found, work) = measured(&mut db, &by_value(), &local, LONG).await?;
	assert_eq!(strategies(&work), [Strategy::Walk]);
	assert_eq!(work.statements, work.shells);
	assert_eq!(work.stop(), Some(Stop::RadiusCovered));
	assert_eq!(ids(&found), expected(&bodies, &by_value(), &local));

	// The nearest first: the walk ends as soon as it has enough.
	let nearest = BodySearch {
		min_value_cr: Some(800_000),
		..BodySearch::default()
	};
	let (found, work) = measured(&mut db, &nearest, &near(10_000.0, 5), LONG).await?;
	assert_eq!(strategies(&work), [Strategy::Walk]);
	assert_eq!(work.statements, work.shells);
	assert_eq!(work.stop(), Some(Stop::EnoughRows));
	assert!(found.search_complete && found.searched_radius_ly < 1_000.0);
	assert_eq!(found.rows.len(), 5);
	Ok(())
}

/// Puts a view in place of systems. Whoever reads a system in a statement without
/// map cells, or one farther than `test.far` along the x axis, sleeps.
const SLOW_VALUES: &str = "ALTER TABLE galaxy.system RENAME TO stored_system;
	CREATE FUNCTION galaxy.wait(x real) RETURNS boolean LANGUAGE plpgsql AS $$ BEGIN
		IF current_query() NOT LIKE '%galaxy.cell(%' OR x > current_setting('test.far')::real THEN
			PERFORM pg_sleep(600);
		END IF;
		RETURN true;
	END $$;
	CREATE VIEW galaxy.system AS SELECT * FROM galaxy.stored_system WHERE galaxy.wait(x)";

#[tokio::test]
#[ignore = "starts an isolated PostgreSQL server"]
async fn a_cut_off_ranking_claims_nothing() -> Result<()> {
	let mut bodies = Random(0x0f0f_1234_dead_beef).bodies(400, 300, 60);
	bodies.push(Body {
		system: 1_000,
		id: 1,
		at: [900.0, 0.0, 0.0],
		class: Some(WATER),
		value: Some(5_000_000),
		..Body::default()
	});
	let server = IsolatedPostgres::start().await?;
	let mut db = server.create_database().await?.connect().await?;
	install(&mut db).await?;
	insert(&mut db, &bodies).await?;
	sqlx::raw_sql(VALUE_INDEX).execute(&mut db).await?;
	sqlx::raw_sql(SLOW_VALUES).execute(&mut db).await?;
	let wide = near(1_000.0, 7);

	// The ranking runs out of its half of the time, and the walk sees everything.
	sqlx::raw_sql("SET test.far = 2000")
		.execute(&mut db)
		.await?;
	let (found, work) = measured(&mut db, &by_value(), &wide, 2 * DEFAULT_TIME).await?;
	assert_eq!(strategies(&work), [Strategy::WholeFirst, Strategy::Walk]);
	assert_eq!(work.stop(), Some(Stop::RadiusCovered));
	assert!(found.search_complete);
	assert_eq!(ids(&found), expected(&bodies, &by_value(), &wide));
	assert_eq!(ids(&found)[0], (1_000, 1));

	// The walk ends before the best one too. The answer covers what the walk saw.
	sqlx::raw_sql("SET test.far = 800").execute(&mut db).await?;
	let start = Instant::now();
	let time = Duration::from_secs(2);
	let (found, work) = measured(&mut db, &by_value(), &wide, time).await?;
	assert!(start.elapsed() < 2 * time, "{:?}", start.elapsed());
	assert_eq!(strategies(&work), [Strategy::WholeFirst, Strategy::Walk]);
	assert_eq!(work.stop(), Some(Stop::StatementTimeout));
	assert_eq!((work.searches, work.incomplete_searches), (1, 1));
	assert!(!found.search_complete);
	assert!(found.searched_radius_ly > 0.0 && found.searched_radius_ly < 900.0);
	let seen = near(found.searched_radius_ly, 7);
	assert_eq!(ids(&found), expected(&bodies, &by_value(), &seen));

	// No time for anything.
	let (found, work) = measured(&mut db, &by_value(), &wide, Duration::ZERO).await?;
	assert_eq!(work.statements, 0);
	assert!(!found.search_complete && found.rows.is_empty());
	assert!(found.searched_radius_ly.abs() < f64::EPSILON);
	Ok(())
}

/// Pages that the searches of this session have read, from memory or not.
async fn pages(db: &mut PgConnection) -> Result<i64> {
	sqlx::raw_sql("SELECT pg_stat_force_next_flush()")
		.execute(&mut *db)
		.await?;
	Ok(sqlx::query_scalar(
		"SELECT blks_hit + blks_read FROM pg_stat_database \
		WHERE datname = current_database()",
	)
	.fetch_one(db)
	.await?)
}

/// 300,000 valuable bodies: a fifth in a dense region within about 500 light-years
/// of the center, the others across a disk. One in a hundred is earthlike. Each
/// system has three more bodies, which have no value.
const GALAXY: &str = "SELECT setseed(0.5);
	CREATE TEMP TABLE given AS
		SELECT n AS system, (r * cos(a))::real AS x, ((random() - 0.5) * h)::real AS y, (r * sin(a))::real AS z,
			(300001 + 3000000 * random() ^ 4)::integer AS value,
			CASE WHEN random() < 0.01 THEN 106 ELSE 107 END AS class
		FROM (SELECT n, 2 * pi() * random() AS a, CASE WHEN n % 5 = 0 THEN 500 ELSE 15000 END * sqrt(random()) AS r,
			CASE WHEN n % 5 = 0 THEN 500 ELSE 2000 END AS h FROM generate_series(1, 300000) AS n) AS given;
	INSERT INTO galaxy.system (address, x, y, z, name) SELECT system, x, y, z, 'System ' || system FROM given;
	INSERT INTO galaxy.body (system_address, body_id, class)
		SELECT system, id, CASE WHEN id = 1 THEN class ELSE 105 END FROM given, generate_series(1, 4) AS id;
	INSERT INTO galaxy.body_value (system_address, x, y, z, value_cr, body_id)
		SELECT system, x, y, z, value, 1 FROM given";

/// Prints what changing values costs with the index and without it.
async fn cost_of_changes(db: &mut PgConnection) -> Result<()> {
	let changes = "UPDATE galaxy.body_value SET value_cr = value_cr + 1 \
		WHERE system_address % 30 = 0";
	for (what, before) in [
		("with", ""),
		("without", "DROP INDEX galaxy.body_value_best"),
	] {
		sqlx::raw_sql(before).execute(&mut *db).await?;
		for clean in ["VACUUM galaxy.body_value", "CHECKPOINT"] {
			sqlx::raw_sql(clean).execute(&mut *db).await?;
		}
		let position = "SELECT (pg_current_wal_insert_lsn() - '0/0'::pg_lsn)::bigint";
		let from: i64 = sqlx::query_scalar(position).fetch_one(&mut *db).await?;
		let start = Instant::now();
		sqlx::raw_sql(changes).execute(&mut *db).await?;
		let time = start.elapsed().as_millis();
		let to: i64 = sqlx::query_scalar(position).fetch_one(&mut *db).await?;
		println!(
			"10,000 changed values {what} the index: {time} ms, {} bytes of WAL",
			to - from
		);
	}
	Ok(())
}

/// Prints what each way costs. Run it with `--release`, because a walk spends much of
/// its time here on the lists of map cells, and `-- --ignored --nocapture manual_`.
#[tokio::test]
#[ignore = "measures searches on an isolated PostgreSQL server"]
async fn manual_cost_of_the_most_valuable_bodies() -> Result<()> {
	let server =
		IsolatedPostgres::start_with_settings(&["shared_buffers=128MB", "work_mem=4MB"]).await?;
	let mut db = server.create_database().await?.connect().await?;
	sqlx::raw_sql("SET statement_timeout = 0")
		.execute(&mut db)
		.await?;
	install(&mut db).await?;
	sqlx::raw_sql(GALAXY).execute(&mut db).await?;
	sqlx::raw_sql("VACUUM ANALYZE").execute(&mut db).await?;
	let start = Instant::now();
	sqlx::raw_sql(VALUE_INDEX).execute(&mut db).await?;
	println!("index built in {} ms", start.elapsed().as_millis());
	for (name, bytes) in sqlx::query_as::<_, (String, i64)>(
		"SELECT c.relname::text, pg_relation_size(c.oid) FROM pg_class AS c
		WHERE c.oid = 'galaxy.body_value'::regclass
			OR c.oid IN (SELECT indexrelid FROM pg_index WHERE indrelid = 'galaxy.body_value'::regclass)
		ORDER BY 1",
	)
	.fetch_all(&mut db)
	.await?
	{
		println!("{name}: {} bytes per row", bytes / 300_000);
	}
	let earthlike = BodySearch {
		classes: vec!["earthlike_world".into()],
		..by_value()
	};
	let nothing = BodySearch {
		classes: vec!["ammonia_world".into()],
		..by_value()
	};
	println!("search     radius  way    statements  shells      ms    pages  complete to");
	let middle = [0.0; 3];
	let cases = [
		(
			"any",
			by_value(),
			middle,
			&[100.0, 400.0, 500.0, 1_000.0, 2_000.0, 10_000.0][..],
		),
		("earthlike", earthlike, middle, &[500.0, 2_000.0, 10_000.0]),
		("no match", nothing, middle, &[500.0, 2_000.0, 10_000.0]),
		// Nothing is near, so the index of the values doesn't end early.
		(
			"far away",
			by_value(),
			[40_000.0, 0.0, 0.0],
			&[500.0, 2_000.0],
		),
	];
	for (name, search, center, radii) in cases {
		for &radius_ly in radii {
			for (way, is_valid) in [("walk", false), ("index", true)] {
				if is_valid && radius_ly < 500.0 {
					continue;
				}
				use_index(&mut db, is_valid).await?;
				let near = Near::new(center, radius_ly, 20).unwrap();
				// The widest walk would take minutes, so it gets the usual time.
				let time = if radius_ly > 5_000.0 {
					DEFAULT_TIME
				} else {
					LONG
				};
				if radius_ly < 2_000.0 || is_valid {
					// Has the pages read into memory.
					measured(&mut db, &search, &near, time).await?;
				}
				let before = pages(&mut db).await?;
				let start = Instant::now();
				let (found, work) = measured(&mut db, &search, &near, time).await?;
				let elapsed = start.elapsed().as_secs_f64() * 1000.0;
				println!(
					"{name:<10} {radius_ly:>6}  {way:<5}  {:>10}  {:>6}  {elapsed:>6.1}  {:>7}  {:.0}",
					work.statements,
					work.shells,
					pages(&mut db).await? - before,
					found.searched_radius_ly,
				);
			}
		}
	}
	cost_of_changes(&mut db).await
}
