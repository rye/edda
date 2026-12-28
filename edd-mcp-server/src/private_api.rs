//! Bounded authenticated private HTTP reads.
use crate::{Bridge, MAX_HTTP_BYTES, commander};
use anyhow::{Context, Result, ensure};
use reqwest::{Response, StatusCode};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

/// What the server has for an answer, unless a call says something else.
const USUAL_TIME: Duration = Duration::from_secs(8);

impl Bridge {
	pub(crate) async fn get(&self, path: &str) -> Result<Value> {
		self.get_limit(path, MAX_HTTP_BYTES).await
	}
	pub(crate) async fn get_limit(&self, path: &str, limit: usize) -> Result<Value> {
		let _permit = Arc::clone(&self.slots)
			.try_acquire_owned()
			.context("too many concurrent bridge calls")?;
		self.get_response_limit(path, limit).await
	}
	pub(crate) async fn get_response(&self, path: &str) -> Result<Value> {
		self.get_response_limit(path, MAX_HTTP_BYTES).await
	}
	pub(crate) async fn get_response_limit(&self, path: &str, limit: usize) -> Result<Value> {
		self.json_response(self.http.get(self.base.join(path)?), limit)
			.await
	}
	/// Posts a search of the typed tables. It passes on why the API refused a
	/// request, because that says what to ask instead.
	pub(crate) async fn post_search(&self, kind: &str, body: &Value) -> Result<Value> {
		self.post_search_within(kind, body, USUAL_TIME).await
	}
	pub(crate) async fn post_search_within(
		&self,
		kind: &str,
		body: &Value,
		time: Duration,
	) -> Result<Value> {
		let _permit = Arc::clone(&self.slots)
			.try_acquire_owned()
			.context("too many concurrent bridge calls")?;
		let url = self.base.join("/v1/galaxy/search/")?.join(kind)?;
		let response = self
			.send_within(self.http.post(url).json(body), time)
			.await?;
		let status = response.status();
		if status.is_success() {
			return bounded_json(response, MAX_HTTP_BYTES).await;
		}
		let body = bounded_json(response, 16_384).await.ok();
		anyhow::bail!("{}", search_error(status, body.as_ref()))
	}
	/// Reads a private endpoint and relays only the listed refusal codes from
	/// a failed response; any other failure withholds the response body.
	pub(crate) async fn get_relaying(
		&self,
		url: reqwest::Url,
		codes: &[(StatusCode, &str)],
	) -> Result<Value> {
		let _permit = Arc::clone(&self.slots)
			.try_acquire_owned()
			.context("too many concurrent bridge calls")?;
		let response = self.send(self.http.get(url)).await?;
		let status = response.status();
		if status.is_success() {
			return bounded_json(response, MAX_HTTP_BYTES).await;
		}
		let body = bounded_json(response, 4096).await.ok();
		anyhow::bail!("{}", relayed_error(status, body.as_ref(), codes))
	}

	async fn json_response(&self, request: reqwest::RequestBuilder, limit: usize) -> Result<Value> {
		let response = self.send(request).await?;
		let status = response.status();
		if status.is_success() {
			return bounded_json(response, limit).await;
		}
		let body = bounded_json(response, 4096).await.ok();
		anyhow::bail!("{}", relayed_error(status, body.as_ref(), &[]))
	}

	pub(crate) async fn send(&self, request: reqwest::RequestBuilder) -> Result<Response> {
		self.send_within(request, USUAL_TIME).await
	}

	async fn send_within(
		&self,
		request: reqwest::RequestBuilder,
		time: Duration,
	) -> Result<Response> {
		let response = self
			.authorize(request)
			.timeout(time)
			.send()
			.await
			.context("server request failed")?;
		self.commander.note(&response)?;
		Ok(response)
	}

	pub(crate) async fn get_scan_response(
		&self,
		url: reqwest::Url,
	) -> std::result::Result<Value, String> {
		let response = self.send(self.http.get(url)).await.map_err(|error| {
			if timed_out(&error) {
				"timeout"
			} else {
				"transport_error"
			}
			.to_owned()
		})?;
		let status = response.status();
		if !status.is_success() {
			let body = bounded_json(response, 4096).await.ok();
			return Err(scan_http_error(status, body.as_ref()));
		}
		bounded_json(response, MAX_HTTP_BYTES)
			.await
			.map_err(|_withheld| "invalid_response".to_owned())
	}
}

pub(crate) fn timed_out(error: &anyhow::Error) -> bool {
	error
		.downcast_ref::<reqwest::Error>()
		.is_some_and(reqwest::Error::is_timeout)
}

fn relayed_error(status: StatusCode, body: Option<&Value>, codes: &[(StatusCode, &str)]) -> String {
	if let Some(message) = commander::refusal(status, body) {
		return message.to_owned();
	}
	let code = body.and_then(|body| body["error"].as_str());
	match code {
		Some(code) if codes.contains(&(status, code)) => code.to_owned(),
		_ => format!("server returned HTTP {status}; response body withheld"),
	}
}

fn search_error(status: StatusCode, body: Option<&Value>) -> String {
	if let Some(message) = commander::refusal(status, body) {
		return message.to_owned();
	}
	let field = |name: &str| body.and_then(|body| body[name].as_str());
	match (status, field("error")) {
		(StatusCode::BAD_REQUEST, Some("refused")) => {
			let detail = field("detail").unwrap_or_default();
			format!("refused: {detail}")
		}
		(StatusCode::CONFLICT, _) => "center_unavailable: no confirmed commander coordinates; \
			supply center [x,y,z] or near_system, or from_system for a route or a tour"
			.to_owned(),
		(
			StatusCode::SERVICE_UNAVAILABLE,
			Some(
				code @ ("typed_galaxy_unavailable"
				| "galaxy_query_timeout"
				| "galaxy_query_busy"
				| "galaxy_query_unavailable"
				| "grand_tour_busy"),
			),
		) => code.to_owned(),
		_ => format!("server returned HTTP {status}; response body withheld"),
	}
}

fn scan_http_error(status: StatusCode, body: Option<&Value>) -> String {
	// Only relay known machine codes. An upstream proxy can return arbitrary JSON.
	let code = body.and_then(|body| body["error"].as_str());
	match (status, code) {
		(StatusCode::UNAUTHORIZED, Some(code @ "unauthorized"))
		| (StatusCode::BAD_REQUEST, Some(code @ "invalid_body_scan_query"))
		| (
			StatusCode::SERVICE_UNAVAILABLE,
			Some(
				code @ ("journal_index_rebuilding"
				| "journal_index_unavailable"
				| "journal_index_scope_changed"
				| "journal_index_fence_unavailable"
				| "journal_index_fence_invalid"
				| "journal_index_fence_timeout"
				| "commander_reader_busy"
				| "store_read_busy"
				| "store_read_timeout"
				| "store_read_worker_unavailable"
				| "store_unavailable"
				| "store_restart_required"),
			),
		) => format!("api_error:{code}"),
		_ => format!("api_error:http_{}", status.as_u16()),
	}
}

pub(crate) async fn bounded_json(mut response: Response, limit: usize) -> Result<Value> {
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

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn relayed_errors_preserve_only_listed_codes_and_status() {
		let codes = [(StatusCode::CONFLICT, "different_markets")];
		let conflict = Some(json!({"error":"different_markets"}));
		assert_eq!(
			relayed_error(StatusCode::CONFLICT, conflict.as_ref(), &codes),
			"different_markets"
		);
		assert_eq!(
			relayed_error(StatusCode::BAD_REQUEST, conflict.as_ref(), &codes),
			"server returned HTTP 400 Bad Request; response body withheld"
		);
		assert_eq!(
			relayed_error(
				StatusCode::CONFLICT,
				Some(&json!({"error":"private_detail"})),
				&codes
			),
			"server returned HTTP 409 Conflict; response body withheld"
		);
	}

	#[test]
	fn changes_search_error_contract_relays_only_safe_details() {
		assert_eq!(
			search_error(
				StatusCode::BAD_REQUEST,
				Some(&json!({"error":"refused","detail":"ask for 1 to 87600 hours"}))
			),
			"refused: ask for 1 to 87600 hours"
		);
		for code in [
			"galaxy_query_timeout",
			"galaxy_query_busy",
			"galaxy_query_unavailable",
		] {
			assert_eq!(
				search_error(
					StatusCode::SERVICE_UNAVAILABLE,
					Some(&json!({"error":code,"detail":"private SQL detail"}))
				),
				code
			);
		}
	}

	#[test]
	fn scan_http_errors_preserve_only_recognized_codes_and_status() {
		let unavailable = StatusCode::SERVICE_UNAVAILABLE;
		assert_eq!(
			scan_http_error(
				unavailable,
				Some(&json!({"error":"journal_index_rebuilding"}))
			),
			"api_error:journal_index_rebuilding"
		);
		assert_eq!(
			scan_http_error(
				unavailable,
				Some(&json!({"error":"private_backend_detail"}))
			),
			"api_error:http_503"
		);
		assert_eq!(
			scan_http_error(
				StatusCode::UNAUTHORIZED,
				Some(&json!({"error":"unauthorized"}))
			),
			"api_error:unauthorized"
		);
	}
}
