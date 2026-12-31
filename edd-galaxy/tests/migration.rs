//! Creating and updating the schema `edda_galaxy`, and which logins may do what.

#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
use anyhow::Result;
use edd_galaxy::{grant_reader, migrate};
use edd_test_support::IsolatedPostgres;
use sqlx::{Connection, PgConnection, raw_sql};

async fn versions(db: &mut PgConnection) -> Result<Vec<i32>> {
	let rows = sqlx::query_scalar("SELECT version FROM edda_galaxy.migration ORDER BY version");
	Ok(rows.fetch_all(db).await?)
}

/// Makes the schema look like one that an earlier build created.
async fn forget(db: &mut PgConnection) -> Result<()> {
	raw_sql(
		"DELETE FROM edda_galaxy.migration WHERE version > 85;
		ALTER TABLE edda_galaxy.migration DROP COLUMN is_breaking;
		DROP TABLE edda_galaxy.spansh_request, edda_galaxy.tile_job;
		UPDATE edda_galaxy.migration SET version = 82, checksum = 'old', shape = '{}';
		INSERT INTO edda_galaxy.migration VALUES (36, 'old', '{}'), (67, 'old', '{}');
		CREATE TABLE edda_galaxy.shard_import (shard integer)",
	)
	.execute(db)
	.await?;
	Ok(())
}

async fn refusal(db: &mut PgConnection) -> String {
	format!("{:#}", migrate(db).await.unwrap_err())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL galaxy migration"]
async fn the_schema_is_created_once_and_checked_afterwards() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let (mut one, mut two) = (database.connect().await?, database.connect().await?);
	let (first, second) = tokio::join!(migrate(&mut one), migrate(&mut two));
	first?;
	second?;
	assert_eq!(versions(&mut one).await?, [85, 93, 94, 99]);

	let mut tx = one.begin().await?;
	raw_sql("ALTER TABLE edda_galaxy.write_timing SET (autovacuum_vacuum_scale_factor = 0.01)")
		.execute(&mut *tx)
		.await?;
	migrate(&mut tx).await?;
	raw_sql("ALTER TABLE edda_galaxy.write_timing ADD COLUMN extra integer")
		.execute(&mut *tx)
		.await?;
	assert!(refusal(&mut tx).await.contains("drift"));
	tx.rollback().await?;

	let mut tx = one.begin().await?;
	// A newer program added something, and this one is started again before it is replaced.
	raw_sql(
		"INSERT INTO edda_galaxy.migration VALUES (1000, '', '{}');
		ALTER TABLE edda_galaxy.write_timing ADD COLUMN extra integer",
	)
	.execute(&mut *tx)
	.await?;
	migrate(&mut tx).await?;
	raw_sql("UPDATE edda_galaxy.migration SET is_breaking = true WHERE version = 1000")
		.execute(&mut *tx)
		.await?;
	assert!(refusal(&mut tx).await.contains("newer program"));
	tx.rollback().await?;

	let mut other = pg.create_database().await?.connect().await?;
	raw_sql("CREATE SCHEMA edda_galaxy")
		.execute(&mut other)
		.await?;
	assert!(
		refusal(&mut other)
			.await
			.contains("that Eddington did not create")
	);
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL galaxy migration"]
async fn a_schema_without_the_replaced_tables_is_taken_over() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	raw_sql("INSERT INTO edda_galaxy.maintenance_status (phase) VALUES ('idle')")
		.execute(&mut db)
		.await?;
	forget(&mut db).await?;

	for (change, message) in [
		("DROP INDEX edda_galaxy.galaxy_query_window_end", "differs"),
		(
			"DELETE FROM edda_galaxy.migration WHERE version = 82",
			"unknown galaxy migration",
		),
		("CREATE TABLE edda_galaxy.entity ()", "drop-retained"),
	] {
		let mut tx = db.begin().await?;
		raw_sql(change).execute(&mut *tx).await?;
		let refusal = refusal(&mut tx).await;
		assert!(refusal.contains(message), "{refusal}");
		tx.rollback().await?;
	}

	for _ in 0..2 {
		migrate(&mut db).await?;
		assert_eq!(versions(&mut db).await?, [36, 67, 82, 85, 93, 94, 99]);
	}
	let (phase, trial): (String, bool) = sqlx::query_as(
		"SELECT phase, to_regnamespace('edd_galaxy_expected') IS NOT NULL
		FROM edda_galaxy.maintenance_status",
	)
	.fetch_one(&mut db)
	.await?;
	assert_eq!((&*phase, trial), ("idle", false));
	pg.stop().await
}

/// Earlier versions had the table of requests as a script that an operator could run.
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL galaxy migration"]
async fn requests_are_added_beside_a_program_that_reads_the_schema() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate(&mut db).await?;
	let requests = "SELECT array_agg(tier || coalesce(outcome, '') ORDER BY tier)
		FROM edda_galaxy.spansh_request";
	let older = "DROP TABLE edda_galaxy.tile_job;
		DELETE FROM edda_galaxy.migration WHERE version > 85;
		ALTER TABLE edda_galaxy.migration DROP COLUMN is_breaking;";
	for (change, expected) in [
		("DROP TABLE edda_galaxy.spansh_request", ["day", "week"]),
		(
			"ALTER TABLE edda_galaxy.spansh_request DROP COLUMN attempts, DROP COLUMN finished_at,
				DROP COLUMN reason;
			UPDATE edda_galaxy.spansh_request SET outcome = 'failed' WHERE tier = 'day'",
			["dayfailed", "week"],
		),
	] {
		raw_sql(older).execute(&mut db).await?;
		raw_sql(change).execute(&mut db).await?;
		let mut running = database.connect().await?;
		let mut reading = running.begin().await?;
		raw_sql(
			"SELECT * FROM edda_galaxy.maintenance_status, edda_galaxy.maintenance_lease,
				edda_galaxy.eddn_worker_status",
		)
		.execute(&mut *reading)
		.await?;
		migrate(&mut db).await?;
		reading.rollback().await?;
		let found: Vec<String> = sqlx::query_scalar(requests).fetch_one(&mut db).await?;
		assert_eq!(found, expected);
	}
	pg.stop().await
}

/// The worker and the dashboard from before migration 0094 go on beside the new table.
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL galaxy migration"]
async fn months_can_be_requested_without_disturbing_older_programs() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	migrate(&mut db).await?;
	raw_sql(
		"DELETE FROM edda_galaxy.migration WHERE version = 94;
		ALTER TABLE edda_galaxy.spansh_request DROP CONSTRAINT spansh_request_tier_check,
			DROP COLUMN attempts, DROP COLUMN finished_at, DROP COLUMN reason,
			ADD CONSTRAINT spansh_request_tier_check CHECK (tier IN ('day', 'week'));
		CREATE ROLE \"the dashboard\";
		GRANT USAGE ON SCHEMA edda_galaxy TO \"the dashboard\";
		GRANT SELECT, UPDATE (requested_at) ON edda_galaxy.spansh_request TO \"the dashboard\";
		-- One that expired before it ever ran, one that did so after another, and one that waits.
		UPDATE edda_galaxy.spansh_request SET requested_at = now() - interval '16 minutes'
			WHERE tier = 'day';
		UPDATE edda_galaxy.spansh_request SET requested_at = now() - interval '1 minute',
			started_at = now() - interval '1 day', outcome = 'completed' WHERE tier = 'week'",
	)
	.execute(&mut db)
	.await?;
	migrate(&mut db).await?;
	migrate(&mut db).await?;
	let waiting = "SELECT array_agg(tier) FROM edda_galaxy.spansh_request
		WHERE requested_at IS NOT NULL AND (started_at IS NULL OR requested_at > started_at)";
	let waits: Vec<String> = sqlx::query_scalar(waiting).fetch_one(&mut db).await?;
	assert_eq!(waits, ["week"]);

	// What an earlier dashboard reads, and what an earlier worker writes.
	let tiers = "SELECT tier FROM edda_galaxy.spansh_request ORDER BY tier LIMIT 2";
	let tiers: Vec<String> = sqlx::query_scalar(tiers).fetch_all(&mut db).await?;
	assert_eq!(tiers, ["day", "week"]);
	raw_sql(
		"UPDATE edda_galaxy.spansh_request SET started_at=clock_timestamp(), outcome='running'
			WHERE tier = 'week';
		UPDATE edda_galaxy.spansh_request SET outcome='unchanged' WHERE tier = 'week';
		SET ROLE \"the dashboard\";
		INSERT INTO edda_galaxy.spansh_request (tier) VALUES ('month') ON CONFLICT DO NOTHING;
		UPDATE edda_galaxy.spansh_request SET requested_at = now() WHERE tier = 'month'",
	)
	.execute(&mut db)
	.await?;
	for refused in [
		"INSERT INTO edda_galaxy.spansh_request (tier, outcome) \
		VALUES ('month', 'completed')",
		"UPDATE edda_galaxy.spansh_request SET outcome = 'completed'",
	] {
		raw_sql(refused).execute(&mut db).await.unwrap_err();
	}
	raw_sql("RESET ROLE").execute(&mut db).await?;
	for refused in [
		"INSERT INTO edda_galaxy.spansh_request (tier) VALUES ('full')",
		"UPDATE edda_galaxy.spansh_request SET reason = 'https://host.invalid failed'",
	] {
		raw_sql(refused).execute(&mut db).await.unwrap_err();
	}
	pg.stop().await
}

/// Whoever may ask for dumps may ask for tiles, without another grant. What runs meanwhile
/// is not disturbed.
#[tokio::test]
#[ignore = "explicit isolated PostgreSQL galaxy migration"]
async fn map_tiles_can_be_requested_by_the_logins_that_request_dumps() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	migrate(&mut db).await?;
	raw_sql(
		"DELETE FROM edda_galaxy.migration WHERE version = 99;
		DROP TABLE edda_galaxy.tile_job;
		CREATE ROLE \"the dashboard\";
		CREATE ROLE reader;
		GRANT USAGE ON SCHEMA edda_galaxy TO \"the dashboard\", reader;
		GRANT SELECT, INSERT (tier), UPDATE (requested_at) ON edda_galaxy.spansh_request
			TO \"the dashboard\";
		GRANT SELECT ON edda_galaxy.spansh_request TO reader",
	)
	.execute(&mut db)
	.await?;
	// A build of the earlier version and its dashboard, in the middle of something.
	let mut running = database.connect().await?;
	let mut writing = running.begin().await?;
	raw_sql(
		"INSERT INTO edda_galaxy.explorer_generation (generation, started_at, format, status, manifest)
			VALUES (1, now(), 1, 'building', '{}');
		UPDATE edda_galaxy.spansh_request SET requested_at = now()",
	)
	.execute(&mut *writing)
	.await?;
	migrate(&mut db).await?;
	migrate(&mut db).await?;
	writing.commit().await?;

	raw_sql(
		"SET ROLE \"the dashboard\";
		UPDATE edda_galaxy.tile_job SET command = 'publish', generation = 1,
			unscanned_check = 'bodies', commanded_at = now(), every_days = 7;
		SELECT * FROM edda_galaxy.tile_job",
	)
	.execute(&mut db)
	.await?;
	for refused in [
		"UPDATE edda_galaxy.tile_job SET is_wanted = true",
		"UPDATE edda_galaxy.tile_job SET status = '{}'",
		"UPDATE edda_galaxy.tile_job SET command = 'restart'",
		"UPDATE edda_galaxy.tile_job SET every_days = 1",
		"INSERT INTO edda_galaxy.tile_job DEFAULT VALUES",
		"DELETE FROM edda_galaxy.tile_job",
		"DELETE FROM edda_galaxy.explorer_generation",
		"RESET ROLE; SET ROLE reader; SELECT * FROM edda_galaxy.tile_job",
		"RESET ROLE; INSERT INTO edda_galaxy.tile_job (singleton) VALUES (false)",
		"UPDATE edda_galaxy.tile_job SET failure = 'cannot read /private/file'",
	] {
		raw_sql(refused).execute(&mut db).await.expect_err(refused);
	}
	pg.stop().await
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL galaxy migration"]
async fn a_reader_gets_the_map_tiles_and_nothing_else() -> Result<()> {
	let mut pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	raw_sql("CREATE ROLE \"galaxy reader\"; CREATE ROLE powerful CREATEDB")
		.execute(&mut db)
		.await?;
	assert!(grant_reader(&mut db, "galaxy reader").await.is_err());
	migrate(&mut db).await?;
	assert!(grant_reader(&mut db, "powerful").await.is_err());
	grant_reader(&mut db, "galaxy reader").await?;
	let readable: Vec<String> = sqlx::query_scalar(
		"SELECT relname::text FROM pg_class
		WHERE relnamespace = 'edda_galaxy'::regnamespace AND relkind = 'r'
			AND has_table_privilege('galaxy reader', oid, 'SELECT') ORDER BY 1",
	)
	.fetch_all(&mut db)
	.await?;
	assert_eq!(readable, ["explorer_generation", "explorer_tile"]);
	raw_sql("SET ROLE \"galaxy reader\"; DELETE FROM edda_galaxy.explorer_tile")
		.execute(&mut db)
		.await
		.unwrap_err();
	pg.stop().await
}
