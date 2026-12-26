use super::*;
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
		"UPDATE edda_galaxy.maintenance_lease SET expires_at = clock_timestamp() - interval '1 second'",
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

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL lease fixture"]
async fn only_the_lease_holder_takes_fresh_requests_once() -> Result<()> {
	use crate::database::maintenance as requests;
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	assert!(!requests::accepts_requests(&mut db).await?);
	sqlx::raw_sql(include_str!(
		"../../../../ops/galaxy-import/spansh-requests.sql"
	))
	.execute(&mut db)
	.await?;
	assert!(requests::accepts_requests(&mut db).await?);
	let owner = Fence::acquire(&mut db, "test-owner").await?.unwrap();
	sqlx::query(
		"UPDATE edda_galaxy.spansh_request SET requested_at=now() - CASE tier WHEN 'day'
		THEN interval '16 minutes' ELSE interval '1 minute' END",
	)
	.execute(&mut db)
	.await?;
	assert_eq!(
		requests::take_request(&mut db, &owner).await?.as_deref(),
		Some("week")
	);
	requests::finish_request(&mut db, &owner, "week", "unchanged").await?;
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

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL lease fixture"]
async fn a_second_holder_with_only_grants_ends_the_requests_of_the_first() -> Result<()> {
	use crate::database::maintenance as requests;
	let pg = IsolatedPostgres::start().await?;
	let database = pg.create_database().await?;
	let mut db = database.connect().await?;
	edd_galaxy::migrate(&mut db).await?;
	sqlx::raw_sql(include_str!(
		"../../../../ops/galaxy-import/spansh-requests.sql"
	))
	.execute(&mut db)
	.await?;
	let first = Fence::acquire(&mut db, "fixture-first").await?.unwrap();
	sqlx::query("UPDATE edda_galaxy.spansh_request SET requested_at = now() WHERE tier = 'day'")
		.execute(&mut db)
		.await?;
	let taken = requests::take_request(&mut db, &first).await?;
	assert_eq!(taken.as_deref(), Some("day"));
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
