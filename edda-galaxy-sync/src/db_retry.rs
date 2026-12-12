use std::time::Duration;

pub fn backoff(error: &anyhow::Error, retries: u32) -> Option<Duration> {
	if retries >= 3 {
		return None;
	}
	let code = error
		.downcast_ref::<sqlx::Error>()?
		.as_database_error()?
		.code()?;
	matches!(code.as_ref(), "40P01" | "40001").then(|| Duration::from_millis(25 << retries))
}
