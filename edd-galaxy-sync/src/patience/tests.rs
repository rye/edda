use super::*;
use anyhow::Context;

fn refusal() -> anyhow::Error {
	io::Error::from_raw_os_error(libc::EPERM).into()
}

#[tokio::test]
async fn an_interrupt_ends_a_retry_and_bounds_later_ones() {
	tokio::time::pause();
	let mut patience = Patience::new(Duration::from_hours(1), async {
		tokio::time::sleep(Duration::from_secs(5)).await;
		Ok(())
	});
	let started = tokio::time::Instant::now();
	let error = patience
		.run("reading", async || Err::<(), _>(refusal()))
		.await
		.unwrap_err();
	assert!(format!("{error:#}").contains("interrupted while reading"));
	assert_eq!(started.elapsed().as_secs(), 5);
	let error = patience
		.run("publishing", async || Err::<(), _>(refusal()))
		.await
		.unwrap_err();
	assert!(format!("{error:#}").contains("interrupted while publishing"));
	assert_eq!(started.elapsed().as_secs(), 15);
}

#[tokio::test]
async fn database_errors_are_not_storage_errors() {
	let mut patience = Patience::new(Duration::from_hours(1), std::future::pending());
	let mut attempts = 0;
	let error = patience
		.run("checking", async || {
			attempts += 1;
			Err::<(), _>(sqlx::Error::Io(io::Error::from_raw_os_error(libc::EPERM)))
				.context("query")
		})
		.await
		.unwrap_err();
	assert!(error.downcast_ref::<sqlx::Error>().is_some(), "{error:#}");
	assert_eq!(attempts, 1);
}
