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
