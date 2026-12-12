//! Bounded authenticated private HTTP reads.
use crate::{Bridge, MAX_HTTP_BYTES};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::time::Duration;
impl Bridge {
	pub(crate) async fn get(&self, path: &str) -> Result<Value> {
		self.get_limit(path, MAX_HTTP_BYTES).await
	}
	pub(crate) async fn get_limit(&self, path: &str, limit: usize) -> Result<Value> {
		let _permit = self
			.slots
			.clone()
			.try_acquire_owned()
			.context("too many concurrent bridge calls")?;
		self.get_response_limit(path, limit).await
	}
	pub(crate) async fn get_response(&self, path: &str) -> Result<Value> {
		self.get_response_limit(path, MAX_HTTP_BYTES).await
	}
	pub(crate) async fn get_response_limit(&self, path: &str, limit: usize) -> Result<Value> {
		self.json_response(self.http.get(self.base.join(path)?), limit, false)
			.await
	}
	pub(crate) async fn post(&self, path: &str, body: &Value) -> Result<Value> {
		let _permit = self
			.slots
			.clone()
			.try_acquire_owned()
			.context("too many concurrent bridge calls")?;
		self.json_response(
			self.http.post(self.base.join(path)?).json(body),
			MAX_HTTP_BYTES,
			true,
		)
		.await
	}
	async fn json_response(
		&self,
		request: reqwest::RequestBuilder,
		limit: usize,
		commodity_errors: bool,
	) -> Result<Value> {
		let mut response = request
			.bearer_auth(self.token.as_str())
			.timeout(Duration::from_secs(8))
			.send()
			.await
			.context("server request failed")?;
		if commodity_errors && response.status() == reqwest::StatusCode::CONFLICT {
			anyhow::bail!(
				"center_unavailable: no confirmed commander coordinates; supply explicit center [x,y,z]"
			);
		}
		ensure!(
			response.status().is_success(),
			"server returned HTTP {}; response body withheld",
			response.status()
		);
		ensure!(
			response.content_length().is_none_or(|n| n <= limit as u64),
			"server response exceeds limit"
		);
		let mut bytes = Vec::new();
		while let Some(chunk) = response
			.chunk()
			.await
			.context("server response interrupted")?
		{
			ensure!(
				bytes.len() + chunk.len() <= limit,
				"server response exceeds limit"
			);
			bytes.extend_from_slice(&chunk);
		}
		serde_json::from_slice(&bytes).context("server returned invalid JSON")
	}
}
