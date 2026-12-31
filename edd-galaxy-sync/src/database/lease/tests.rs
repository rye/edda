use super::*;
use crate::{
	artifact_kind::ArtifactKind,
	maintenance::{Outcome, Reason},
};
use edd_test_support::IsolatedPostgres;

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL lease fixture"]
async fn expiry_takeover_rejects_stale_writers() -> Result<()> {
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut first = database.connect().await?;
	let mut second = database.connect().await?;
	edd_galaxy::migrate(&mut first).await?;
	let former = Fence::acquire(&mut first, "fixture-first").await?.unwrap();
	assert!(
		Fence::acquire(&mut second, "fixture-second")
			.await?
			.is_none()
	);
	former.renew(&mut second).await?;

	let mut writing = first.begin().await?;
	former.check(&mut writing).await?;
	sqlx::query(
		"UPDATE edda_galaxy.maintenance_lease \
		SET expires_at = clock_timestamp() - interval '1 second'",
	)
	.execute(&mut second)
	.await?;
	assert!(
		Fence::acquire(&mut second, "fixture-second")
			.await?
			.is_none()
	);
	writing.commit().await?;
	drop(first);

	let current = Fence::acquire(&mut second, "fixture-second")
		.await?
		.unwrap();
	assert!(current.token > former.token);
	let mut stale = database.connect().await?;
	let mut write = stale.begin().await?;
	let error = former.check(&mut write).await.unwrap_err();
	assert!(error.to_string().contains("fencing check failed"));
	write.rollback().await?;
	let mut write = second.begin().await?;
	current.check(&mut write).await?;
	write.commit().await?;
	Ok(())
}

/// The table as migration 0093 made it.
const BEFORE_0094: &str =
	"ALTER TABLE edda_galaxy.spansh_request DROP CONSTRAINT spansh_request_tier_check,
		DROP COLUMN attempts, DROP COLUMN finished_at, DROP COLUMN reason,
		ADD CONSTRAINT spansh_request_tier_check CHECK (tier IN ('day', 'week'))";

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL lease fixture"]
async fn only_the_lease_holder_takes_fresh_requests_once() -> Result<()> {
	use crate::database::maintenance as requests;
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	sqlx::raw_sql(BEFORE_0094).execute(&mut db).await?;
	assert!(requests::accepts_requests(&mut db).await?);
	let owner = Fence::acquire(&mut db, "test-owner").await?.unwrap();
	sqlx::query(
		"UPDATE edda_galaxy.spansh_request SET requested_at=now() - CASE tier WHEN 'day'
		THEN interval '16 minutes' ELSE interval '1 minute' END",
	)
	.execute(&mut db)
	.await?;
	assert_eq!(
		requests::take_request(&mut db, &owner).await?,
		Some(ArtifactKind::Week)
	);
	requests::finish_request(
		&mut db,
		&owner,
		ArtifactKind::Week,
		Outcome::Failed(Reason::Gap),
	)
	.await?;
	assert_eq!(requests::take_request(&mut db, &owner).await?, None);
	owner.release(&mut db).await?;
	assert!(
		requests::take_request(&mut db, &owner)
			.await
			.unwrap_err()
			.is::<Fenced>()
	);
	Ok(())
}

/// Tier, outcome, reason and attempts, in the order of the queue.
async fn queue(db: &mut Connection) -> Result<Vec<(String, Option<String>, Option<String>, i16)>> {
	Ok(sqlx::query_as(
		"SELECT tier, outcome, reason, attempts \
		FROM edda_galaxy.spansh_request ORDER BY requested_at",
	)
	.fetch_all(db)
	.await?)
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL lease fixture"]
async fn a_queue_keeps_its_order_and_outlives_its_worker() -> Result<()> {
	use crate::database::maintenance as requests;
	let pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.spansh_request (tier) VALUES ('month');
		UPDATE edda_galaxy.spansh_request SET requested_at = now() - CASE tier
			WHEN 'month' THEN interval '9 hours' WHEN 'day' THEN interval '8 hours'
			ELSE interval '7 hours' END",
	)
	.execute(&mut db)
	.await?;
	let row = |tier: &str, outcome: Option<&str>, reason: Option<&str>, attempts| {
		(
			tier.to_owned(),
			outcome.map(str::to_owned),
			reason.map(str::to_owned),
			attempts,
		)
	};
	// Each worker stops in the middle of the month, and the others wait.
	for attempt in 1..=3 {
		let owner = Fence::acquire(&mut db, "fixture").await?.unwrap();
		requests::interrupt_requests(&mut db, &owner).await?;
		assert_eq!(
			requests::take_request(&mut db, &owner).await?,
			Some(ArtifactKind::Month)
		);
		assert_eq!(
			queue(&mut db).await?,
			[
				row("month", Some("running"), None, attempt),
				row("day", None, None, 0),
				row("week", None, None, 0)
			]
		);
		if attempt == 2 {
			// This one could still say so.
			requests::finish_request(&mut db, &owner, ArtifactKind::Month, Outcome::Interrupted)
				.await?;
			assert_eq!(queue(&mut db).await?[0], row("month", None, None, 2));
		}
		owner.release(&mut db).await?;
	}
	let owner = Fence::acquire(&mut db, "fixture").await?.unwrap();
	for (tier, outcome) in [
		(ArtifactKind::Day, Outcome::Completed),
		(ArtifactKind::Week, Outcome::Failed(Reason::Gap)),
	] {
		assert_eq!(requests::take_request(&mut db, &owner).await?, Some(tier));
		requests::finish_request(&mut db, &owner, tier, outcome).await?;
	}
	assert_eq!(requests::take_request(&mut db, &owner).await?, None);
	assert_eq!(
		queue(&mut db).await?,
		[
			row("month", Some("interrupted"), None, 3),
			row("day", Some("completed"), None, 1),
			row("week", Some("failed"), Some("gap"), 1)
		]
	);
	// A new request starts from the beginning.
	sqlx::query(
		"UPDATE edda_galaxy.spansh_request \
		SET requested_at = clock_timestamp() WHERE tier <> 'day'",
	)
	.execute(&mut db)
	.await?;
	requests::take_request(&mut db, &owner).await?;
	let fresh = queue(&mut db).await?;
	let running = fresh.iter().find(|row| row.1.as_deref() == Some("running"));
	assert_eq!(running.unwrap().3, 1);
	assert!(
		fresh
			.iter()
			.all(|row| row.1.as_deref() != Some("running") || row.2.is_none())
	);
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL lease fixture"]
async fn what_expired_under_an_earlier_worker_stays_ended() -> Result<()> {
	use crate::database::maintenance as requests;
	let pg = IsolatedPostgres::start().await?;
	let mut db = pg.create_database().await?.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	// The status row as a worker from before migration 0094 writes it. One request never ran,
	// one did so before, and one is still new.
	sqlx::raw_sql(
		"INSERT INTO edda_galaxy.maintenance_status (phase, lease_holder, chain_state)
			VALUES ('idle', gen_random_uuid(), '{\"chain\":{}}');
		INSERT INTO edda_galaxy.spansh_request (tier) VALUES ('month');
		UPDATE edda_galaxy.spansh_request SET requested_at = now() - CASE tier
			WHEN 'month' THEN interval '14 minutes' ELSE interval '16 minutes' END;
		UPDATE edda_galaxy.spansh_request SET started_at = now() - interval '1 day',
			outcome = 'completed' WHERE tier = 'day'",
	)
	.execute(&mut db)
	.await?;
	let owner = Fence::acquire(&mut db, "fixture").await?.unwrap();
	requests::interrupt_requests(&mut db, &owner).await?;
	let row = |tier: &str, outcome: Option<&str>, is_ended| {
		(tier.to_owned(), outcome.map(str::to_owned), is_ended)
	};
	let rows: Vec<(String, Option<String>, bool)> = sqlx::query_as(
		"SELECT tier, outcome, requested_at IS NOT DISTINCT FROM started_at
		FROM edda_galaxy.spansh_request ORDER BY tier",
	)
	.fetch_all(&mut db)
	.await?;
	let expected = [
		row("day", Some("completed"), true),
		row("month", None, false),
		row("week", None, true),
	];
	assert_eq!(rows, expected);
	let taken = requests::take_request(&mut db, &owner).await?;
	assert_eq!(taken, Some(ArtifactKind::Month));
	requests::finish_request(&mut db, &owner, ArtifactKind::Month, Outcome::Completed).await?;
	assert_eq!(requests::take_request(&mut db, &owner).await?, None);

	// This worker keeps its queue, so the next one goes on with it.
	sqlx::raw_sql(
		"UPDATE edda_galaxy.maintenance_status SET chain_state = '{\"queues_requests\":true}';
		UPDATE edda_galaxy.spansh_request SET requested_at = started_at + interval '1 minute'
			WHERE tier = 'day'",
	)
	.execute(&mut db)
	.await?;
	requests::interrupt_requests(&mut db, &owner).await?;
	let taken = requests::take_request(&mut db, &owner).await?;
	assert_eq!(taken, Some(ArtifactKind::Day));
	Ok(())
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL lease fixture"]
async fn a_second_holder_with_only_grants_ends_the_requests_of_the_first() -> Result<()> {
	use crate::database::maintenance as requests;
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	sqlx::raw_sql(BEFORE_0094).execute(&mut db).await?;
	let first = Fence::acquire(&mut db, "fixture-first").await?.unwrap();
	sqlx::query("UPDATE edda_galaxy.spansh_request SET requested_at = now() WHERE tier = 'day'")
		.execute(&mut db)
		.await?;
	let taken = requests::take_request(&mut db, &first).await?;
	assert_eq!(taken, Some(ArtifactKind::Day));
	// It dies here. A finished request keeps its outcome.
	sqlx::raw_sql(
		"UPDATE edda_galaxy.spansh_request SET outcome = 'completed' WHERE tier = 'week';
		UPDATE edda_galaxy.maintenance_lease SET expires_at = clock_timestamp() - interval '1 second';
		CREATE ROLE request_worker;
		GRANT USAGE ON SCHEMA edda_galaxy TO request_worker;
		GRANT SELECT ON edda_galaxy.maintenance_lease TO request_worker;
		GRANT UPDATE ON edda_galaxy.spansh_request TO request_worker;",
	)
	.execute(&mut db)
	.await?;
	let second = Fence::acquire(&mut db, "fixture-second").await?.unwrap();

	let mut worker = database.connect().await?;
	sqlx::query("SET ROLE request_worker")
		.execute(&mut worker)
		.await?;
	assert!(!requests::accepts_requests(&mut worker).await?);
	sqlx::query("GRANT SELECT ON edda_galaxy.spansh_request TO request_worker")
		.execute(&mut db)
		.await?;
	assert!(requests::accepts_requests(&mut worker).await?);
	let stale = requests::interrupt_requests(&mut worker, &first).await;
	assert!(stale.unwrap_err().is::<Fenced>());
	requests::interrupt_requests(&mut worker, &second).await?;
	let outcomes: Vec<String> =
		sqlx::query_scalar("SELECT outcome FROM edda_galaxy.spansh_request ORDER BY tier")
			.fetch_all(&mut worker)
			.await?;
	assert_eq!(outcomes, ["interrupted", "completed"]);
	assert_eq!(requests::take_request(&mut worker, &second).await?, None);
	Ok(())
}
