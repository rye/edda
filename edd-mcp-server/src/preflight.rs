//! Explicit diagnostics. Only fixed local messages reach the caller.
use crate::Bridge;
use anyhow::{Result, anyhow, bail};
use reqwest::{StatusCode, header::HeaderValue};
use std::time::Duration;

pub(super) async fn run(bridge: &Bridge) -> Result<()> {
	let mut authorization =
		HeaderValue::from_str(&format!("Bearer {}", bridge.token.expose_secret()))
			.map_err(|_withheld| anyhow!("invalid reader credential: check token file contents"))?;
	authorization.set_sensitive(true);
	let response = bridge
		.http
		.head(bridge.base.join("/health/reader")?)
		.header(reqwest::header::AUTHORIZATION, authorization)
		.timeout(Duration::from_secs(3))
		.send()
		.await;
	let message = assess(
		response.ok().map(|r| r.status()),
		bridge.catalog.as_ref().map(super::catalog::Catalog::ready),
	)
	.await?;
	eprintln!("{message}");
	Ok(())
}

async fn assess(
	status: Option<StatusCode>,
	catalog: Option<impl Future<Output = Result<()>>>,
) -> Result<&'static str> {
	match status {
		Some(StatusCode::NO_CONTENT) => (),
		Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
			bail!("reader credential rejected: check the independent ingestion reader token")
		}
		Some(StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED) => {
			bail!("upstream reader probe unavailable: check the ingestion URL and API version")
		}
		_ => bail!("upstream unavailable: check ingestion API readiness, URL and TLS connectivity"),
	}
	if let Some(probe) = catalog {
		probe.await.map_err(|_withheld| {
			anyhow!(
				"catalog reader unavailable: check the configured database, restricted login and read grants"
			)
		})?;
		Ok("Upstream reader and configured catalog reader checks passed.")
	} else {
		Ok("Upstream reader check passed. Catalog reader is unconfigured.")
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::future::{Ready, ready};

	#[tokio::test]
	async fn reports_only_proven_dependencies_and_redacts_errors() {
		let absent = || None::<Ready<Result<()>>>;
		for status in [
			None,
			Some(StatusCode::OK),
			Some(StatusCode::SERVICE_UNAVAILABLE),
		] {
			assert!(
				assess(status, absent())
					.await
					.unwrap_err()
					.to_string()
					.contains("upstream unavailable")
			);
		}
		for status in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
			assert!(
				assess(
					Some(status),
					Some(async { panic!("catalog after rejection") })
				)
				.await
				.unwrap_err()
				.to_string()
				.contains("credential rejected")
			);
		}
		let ok = Some(StatusCode::NO_CONTENT);
		assert!(assess(ok, absent()).await.unwrap().contains("unconfigured"));
		assert!(
			assess(ok, Some(ready(Ok(()))))
				.await
				.unwrap()
				.contains("catalog reader checks passed")
		);
		let error = assess(ok, Some(ready(Err(anyhow!("private-detail")))))
			.await
			.unwrap_err();
		assert!(error.to_string().contains("catalog reader unavailable"));
		assert!(!format!("{error:#}").contains("private-detail"));
	}
}
