//! The whole way of a request, against a PostgreSQL of its own.
use super::*;
use crate::{
	explorer_tiles::tests::{
		fill, generations as stored_generations, newest_ready, report_bodies, socket_url,
	},
	reporting,
	typed_tests::until,
};
use anyhow::ensure;
use chrono::TimeDelta;
use edd_eddn::storage::{atomic, lock};
use edd_test_support::IsolatedPostgres;
use sqlx::PgConnection;
use std::fs;

struct Service {
	url: String,
	root: tempfile::TempDir,
	fence: Fence,
	turns: Turns,
}

impl Service {
	async fn new(db: &mut PgConnection, url: String) -> Result<Self> {
		let fence = Fence::acquire(db, "fixture").await?.context("lease")?;
		// Nothing renews it here.
		sqlx::query(
			"UPDATE edda_galaxy.maintenance_lease \
			SET expires_at = now() + interval '1 hour'",
		)
		.execute(db)
		.await?;
		Ok(Self {
			url,
			root: tempfile::tempdir()?,
			fence,
			turns: Turns::new(),
		})
	}

	fn start(&self, reserve: u64) -> Tiles {
		let root = self.root.path();
		let guard = ResourceGuard {
			root: root.to_owned(),
			database_volume: Some(root.to_owned()),
			reserve,
			reporting: reporting::Config::default(),
			fence: Some(self.fence.clone()),
			hosted: false,
		};
		Tiles::start(root, Some(&self.url), &guard, &self.fence, &self.turns)
	}
}

/// What the dashboard writes.
async fn ask(db: &mut PgConnection, command: &str, generation: Option<i64>) -> Result<()> {
	sqlx::query(
		"UPDATE edda_galaxy.tile_job SET command = $1, generation = $2, unscanned_check = 'bodies',
			commanded_at = clock_timestamp()",
	)
	.bind(command)
	.bind(generation)
	.execute(db)
	.await?;
	Ok(())
}

async fn reached(db: &mut PgConnection, condition: &str) -> Result<()> {
	let query = format!("SELECT coalesce({condition}, false) FROM edda_galaxy.tile_job");
	if let Err(error) = until(db, &query).await {
		let job: Value = sqlx::query_scalar("SELECT to_jsonb(j) FROM edda_galaxy.tile_job j")
			.fetch_one(db)
			.await?;
		return Err(error.context(format!("{condition}: {job:#}")));
	}
	Ok(())
}

const ANSWERED: &str = "answered_at >= commanded_at AND refusal IS NULL";
const STAGED: &str = "status->'build'->>'is_staged' = 'true' AND NOT is_wanted AND NOT is_running";

/// Publishes the map 2, as if the service had ended before it saved that this was done.
async fn publish_without_the_last_checkpoint(
	db: &mut PgConnection,
	service: &Service,
	tiles: Tiles,
) -> Result<Tiles> {
	ask(db, "build", None).await?;
	reached(db, STAGED).await?;
	ensure!(newest_ready(db).await? == Some(1), "not without a look");
	let scratch = service::scratch(service.root.path());
	let staged = fs::read(scratch.join("state.json"))?;
	ask(db, "publish", Some(2)).await?;
	reached(db, ANSWERED).await?;
	reached(db, "status->>'back_to' = '1'").await?;
	tiles.stop().await;
	fs::write(scratch.join("state.json"), staged)?;
	sqlx::query("UPDATE edda_galaxy.tile_job SET status = NULL")
		.execute(&mut *db)
		.await?;
	let tiles = service.start(0);
	reached(db, "status->'build' = 'null' AND failure IS NULL").await?;
	ensure!(newest_ready(db).await? == Some(2));
	ensure!(service::checkpoint(&scratch).is_none());
	Ok(tiles)
}

/// After the map 2 was withdrawn and 3 published, which goes back to 1.
async fn remove_a_withdrawn_map(db: &mut PgConnection) -> Result<()> {
	reached(
		db,
		r#"status->'removable' = '[{"generation":"2","last_of_format":false}]'"#,
	)
	.await?;
	ask(db, "remove", Some(1)).await?;
	reached(db, "refusal = 'changed'").await?;
	ask(db, "remove", Some(2)).await?;
	reached(db, ANSWERED).await?;
	let tiles: i64 =
		sqlx::query_scalar("SELECT count(*) FROM edda_galaxy.explorer_tile WHERE generation = 2")
			.fetch_one(&mut *db)
			.await?;
	ensure!(tiles == 0);
	ensure!(stored_generations(db).await? == [(1, "ready".into()), (3, "ready".into())]);
	Ok(())
}

async fn fixture(pg: &IsolatedPostgres) -> Result<(PgConnection, Service)> {
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	edd_galaxy_store::install(&mut db).await?;
	let store = fill(&mut db, Utc::now()).await?;
	report_bodies(&mut db, &store).await?;
	let url = socket_url(pg, database.name())?;
	let service = Service::new(&mut db, url).await?;
	Ok((db, service))
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL map tile requests"]
async fn requests_wait_build_publish_and_go_back() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let (mut db, service) = fixture(&pg).await?;
	let root = service.root.path().to_owned();
	let pass = service.turns.take().await;
	let tiles = service.start(0);

	// One reason after another keeps it from starting.
	ask(&mut db, "build", None).await?;
	let waits = |reason| format!("is_wanted AND status->>'waiting' = '{reason}'");
	reached(&mut db, &waits("maintenance")).await?;
	let hold = import_hold::Hold {
		reason: "compare first".into(),
		since: Utc::now(),
		until: Utc::now() + TimeDelta::hours(1),
	};
	atomic(&root.join("import-hold.json"), &hold)?;
	reached(&mut db, &waits("hold")).await?;
	drop(pass);
	let importing = lock(&root, "import.lock")?;
	fs::remove_file(root.join("import-hold.json"))?;
	reached(&mut db, &waits("import")).await?;
	ensure!(stored_generations(&mut db).await?.is_empty());
	drop(importing);

	// It measures, builds and then waits for an administrator.
	reached(&mut db, STAGED).await?;
	reached(
		&mut db,
		"(estimate->>'systems')::bigint > 5000 AND (status->'room'->>'needed_bytes')::bigint > 0
			AND status->'build'->'problems' = '[\"nothing_to_compare\"]'
			AND status->'build'->'format' = '3'
			AND (status->'build'->'numbers'->>'systems')::bigint > 5000",
	)
	.await?;
	ensure!(newest_ready(&mut db).await?.is_none());
	ask(&mut db, "publish", Some(9)).await?;
	reached(
		&mut db,
		"answered_at >= commanded_at AND refusal = 'changed'",
	)
	.await?;
	ask(&mut db, "publish", Some(1)).await?;
	reached(&mut db, ANSWERED).await?;
	ensure!(newest_ready(&mut db).await? == Some(1));
	reached(
		&mut db,
		"status->'build' = 'null' AND status->'back_to' = 'null'",
	)
	.await?;

	let tiles = publish_without_the_last_checkpoint(&mut db, &service, tiles).await?;
	ask(&mut db, "roll_back", Some(2)).await?;
	reached(&mut db, ANSWERED).await?;
	ensure!(newest_ready(&mut db).await? == Some(1));
	ask(&mut db, "roll_back", Some(1)).await?;
	reached(&mut db, "refusal = 'nothing_to_go_back_to'").await?;

	// A build of the command line holds the lock of the database.
	let mut other = database::connect(Some(&service.url)).await?;
	ensure!(generations::lock(&mut other).await?);
	ask(&mut db, "build", None).await?;
	reached(
		&mut db,
		"refusal = 'other_build' AND status->>'other_build' = 'true'",
	)
	.await?;
	database::close(other).await?;
	reached(&mut db, "status->>'other_build' = 'false'").await?;

	// An old map is replaced without a request, since nothing speaks against the new one.
	sqlx::raw_sql(
		"UPDATE edda_galaxy.explorer_generation SET started_at = started_at - interval '8 days'
		WHERE generation = 1;
		UPDATE edda_galaxy.coverage_snapshot SET observed_at = observed_at - interval '8 days'
		WHERE kind = 'store';
		UPDATE edda_galaxy.tile_job SET every_days = 7",
	)
	.execute(&mut db)
	.await?;
	tiles.stop().await;
	sqlx::query("UPDATE edda_galaxy.tile_job SET tried_at = NULL")
		.execute(&mut db)
		.await?;
	let tiles = service.start(0);
	reached(
		&mut db,
		"is_automatic AND NOT is_wanted AND status->'build' = 'null'",
	)
	.await?;
	ensure!(newest_ready(&mut db).await? == Some(3));
	remove_a_withdrawn_map(&mut db).await?;
	reached(
		&mut db,
		"(status->>'next_automatic_at')::timestamptz > now() + interval '6 days'",
	)
	.await?;
	tiles.stop().await;
	drop(db);
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL map tile interruption"]
async fn a_build_gives_way_and_survives_restarts() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let (mut db, service) = fixture(&pg).await?;

	// Without space nothing begins.
	let tiles = service.start(u64::MAX / 2);
	ask(&mut db, "build", None).await?;
	reached(&mut db, "failure = 'no_space' AND NOT is_wanted").await?;
	ensure!(stored_generations(&mut db).await?.is_empty());
	tiles.stop().await;

	// The scan waits for this lock, so that a pass is due in the middle of the build.
	let mut blocking = database::connect(Some(&service.url)).await?;
	let block = "BEGIN; LOCK TABLE galaxy.body IN ACCESS EXCLUSIVE MODE";
	sqlx::raw_sql(block).execute(&mut blocking).await?;
	let tiles = service.start(0);
	ask(&mut db, "build", None).await?;
	let begun = "is_running AND status->>'activity' = 'building' AND wanted_generation = 1";
	reached(&mut db, begun).await?;
	let pass = tokio::spawn({
		let turns = service.turns.clone();
		async move { turns.take().await }
	});
	reached(&mut db, "status->>'is_stopping' = 'true'").await?;
	ensure!(!pass.is_finished());
	sqlx::raw_sql("ROLLBACK").execute(&mut blocking).await?;
	let pass = tokio::time::timeout(Duration::from_secs(30), pass).await??;
	reached(
		&mut db,
		"is_wanted AND NOT is_running AND status->>'waiting' = 'maintenance'",
	)
	.await?;
	reached(
		&mut db,
		"status->'build'->>'is_staged' = 'false' AND attempts = 0",
	)
	.await?;

	// The service ends without a chance to say so, and the next one goes on.
	tiles.stop().await;
	drop(pass);
	sqlx::query("UPDATE edda_galaxy.tile_job SET is_running = true")
		.execute(&mut db)
		.await?;
	let tiles = service.start(0);
	reached(&mut db, STAGED).await?;
	ensure!(stored_generations(&mut db).await? == [(1, "building".into())]);
	ask(&mut db, "discard", Some(1)).await?;
	reached(&mut db, ANSWERED).await?;
	ensure!(stored_generations(&mut db).await?.is_empty());
	reached(&mut db, "status->'build' = 'null'").await?;

	// Stopping keeps what is done until someone discards it.
	sqlx::raw_sql(block).execute(&mut blocking).await?;
	ask(&mut db, "build", None).await?;
	reached(&mut db, "is_running AND status->>'activity' = 'building'").await?;
	ask(&mut db, "stop", None).await?;
	reached(&mut db, "status->>'is_stopping' = 'true'").await?;
	sqlx::raw_sql("ROLLBACK").execute(&mut blocking).await?;
	reached(&mut db, ANSWERED).await?;
	reached(
		&mut db,
		"NOT is_wanted AND status->'build'->>'is_staged' = 'false'",
	)
	.await?;

	// Its files are gone.
	tiles.stop().await;
	fs::remove_dir_all(service::scratch(service.root.path()))?;
	let tiles = service.start(0);
	ask(&mut db, "build", None).await?;
	reached(
		&mut db,
		"refusal = 'elsewhere' AND status->'build'->>'trouble' = 'elsewhere'",
	)
	.await?;
	let generation: i64 = stored_generations(&mut db).await?[0].0;
	ask(&mut db, "discard", Some(generation)).await?;
	reached(&mut db, ANSWERED).await?;
	ensure!(stored_generations(&mut db).await?.is_empty());

	tiles.stop().await;
	drop((db, blocking));
	pg.stop().await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit isolated PostgreSQL map tile estimate"]
async fn a_slow_estimate_ends_with_a_result_or_a_stop() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let (mut db, service) = fixture(&pg).await?;
	let mut blocking = database::connect(Some(&service.url)).await?;
	let block = "BEGIN; LOCK TABLE galaxy.body IN ACCESS EXCLUSIVE MODE";
	let tiles = service.start(0);
	let measuring = "is_running AND status->>'activity' = 'measuring'";

	// The service looks for new requests several times while the sample waits for the lock.
	sqlx::raw_sql(block).execute(&mut blocking).await?;
	ask(&mut db, "measure", None).await?;
	reached(&mut db, measuring).await?;
	for _ in 0..8 {
		tokio::time::sleep(POLL / 2).await;
		let goes_on: bool = sqlx::query_scalar(
			"SELECT is_running AND status->>'is_stopping' = 'false' \
			FROM edda_galaxy.tile_job",
		)
		.fetch_one(&mut db)
		.await?;
		ensure!(goes_on, "its own request stopped the estimate");
	}
	sqlx::raw_sql("ROLLBACK").execute(&mut blocking).await?;
	reached(&mut db, ANSWERED).await?;
	reached(
		&mut db,
		"(estimate->>'systems')::bigint > 5000 AND NOT is_running AND NOT is_wanted",
	)
	.await?;

	// Another request does stop it.
	sqlx::raw_sql(block).execute(&mut blocking).await?;
	ask(&mut db, "measure", None).await?;
	reached(&mut db, measuring).await?;
	ask(&mut db, "stop", None).await?;
	reached(&mut db, "status->>'is_stopping' = 'true'").await?;
	sqlx::raw_sql("ROLLBACK").execute(&mut blocking).await?;
	reached(&mut db, ANSWERED).await?;
	reached(&mut db, "NOT is_running AND status->>'activity' = 'idle'").await?;

	tiles.stop().await;
	drop((db, blocking));
	pg.stop().await
}

#[test]
fn the_time_left_follows_the_pace_of_the_phase() {
	let start = Instant::now();
	let at = |seconds| start + Duration::from_secs(seconds);
	let mut pace = Pace::default();
	assert_eq!(pace.seconds_left(Phase::Scan, Some(0.5), at(0)), None);
	assert_eq!(pace.seconds_left(Phase::Scan, Some(0.55), at(30)), None);
	let left = pace.seconds_left(Phase::Scan, Some(0.6), at(100));
	assert!(left.is_some_and(|left| (399..=400).contains(&left)));
	// Another phase has a pace of its own, or none.
	assert_eq!(pace.seconds_left(Phase::Dedupe, Some(0.1), at(200)), None);
	assert_eq!(pace.seconds_left(Phase::Top, None, at(300)), None);
}
