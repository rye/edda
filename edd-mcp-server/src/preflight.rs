//! Explicit diagnostics. Only fixed local messages reach the caller.
use crate::Bridge;
use anyhow::{Result, anyhow, bail};
use reqwest::{StatusCode, header::HeaderValue};
use std::time::Duration;

pub(super) async fn run(bridge: &Bridge) -> Result<()> {
	let mut authorization =
		HeaderValue::from_str(&format!("Bearer {}", bridge.token.expose_secret())).map_err(
			|_withheld| anyhow!("invalid reader credential: check the content of the token file"),
		)?;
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
			bail!(
				"the API refused the reader token. Use the token of its reader_token_file, not the one of the collector"
			)
		}
		Some(StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED) => {
			bail!(
				"the server does not answer like the Eddington API. Check the address in --server, and whether the API is up to date"
			)
		}
		_ => bail!("cannot use the API. Check that it is running, and the address in --server"),
	}
	if let Some(probe) = catalog {
		probe.await.map_err(|_withheld| {
			anyhow!(
				"cannot read the material catalog. Check --catalog-database and --catalog-user, and that the login may only read"
			)
		})?;
		Ok("The API accepts the reader token, and the material catalog can be read")
	} else {
		Ok(
			"The API accepts the reader token. No material catalog is set, so the few tools that need it will fail",
		)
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
					.contains("cannot use the API")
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
				.contains("refused the reader token")
			);
		}
		let ok = Some(StatusCode::NO_CONTENT);
		assert!(
			assess(ok, absent())
				.await
				.unwrap()
				.contains("No material catalog")
		);
		assert!(
			assess(ok, Some(ready(Ok(()))))
				.await
				.unwrap()
				.contains("catalog can be read")
		);
		let error = assess(ok, Some(ready(Err(anyhow!("private-detail")))))
			.await
			.unwrap_err();
		assert!(
			error
				.to_string()
				.contains("cannot read the material catalog")
		);
		assert!(!format!("{error:#}").contains("private-detail"));
	}
}
