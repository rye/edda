//! Which commander a tool call is about.
//!
//! A tool doesn't handle this itself. The call runs on a copy of the bridge that
//! has the choice, and every request to the API carries it.
use crate::{Bridge, event_wait::UpstreamStatus, tools::json_result};
use anyhow::{Result, ensure};
use edd_domain::CommanderId;
use reqwest::{RequestBuilder, Response, StatusCode};
use rmcp::{
	ErrorData, RoleServer,
	handler::server::router::tool::ToolRouter,
	model::{CallToolRequestParams, CallToolResult, ContentBlock},
	service::RequestContext,
	tool, tool_router,
};
use serde_json::{Value, json};
use std::sync::{Arc, OnceLock};

const ARGUMENT: &str = "commander";
/// The API names the commander that a response describes.
const HEADER: &str = "x-eddington-commander";

/// Tools that read no commander's data. Every other tool takes the argument.
const PUBLIC: [&str; 6] = [
	"get_body",
	"get_cache_coverage",
	"get_query_performance",
	"get_system",
	"get_write_timing",
	"list_commanders",
];

#[derive(Clone, Default)]
pub(crate) struct Choice {
	/// The commander to ask for. The API picks the only one if this is `None`.
	pub(crate) asked: Option<CommanderId>,
	/// The commander that the API answered for.
	answered: Arc<OnceLock<String>>,
}

impl Choice {
	pub(crate) fn new(asked: Option<CommanderId>) -> Self {
		Self {
			asked,
			answered: Arc::default(),
		}
	}

	pub(crate) fn answered(&self) -> Option<&str> {
		self.answered.get().map(String::as_str)
	}

	/// Remembers whom a response is about.
	///
	/// # Errors
	/// Returns an error if a private read doesn't say that it is about the asked
	/// commander. An API from before there were several ignores the choice.
	pub(crate) fn note(&self, response: &Response) -> Result<()> {
		let id = response
			.headers()
			.get(HEADER)
			.and_then(|id| CommanderId::new(id.to_str().ok()?).ok());
		if let Some(id) = &id {
			self.answer(id.as_str());
		}
		let path = response.url().path();
		let is_private =
			path.starts_with("/v1/commander/") || path.starts_with("/v1/galaxy/search/");
		if response.status().is_success() && is_private && self.asked.is_some() {
			ensure!(
				id == self.asked,
				"the server did not answer for the commander that was asked for; update it"
			);
		}
		Ok(())
	}

	pub(crate) fn answer(&self, id: &str) {
		self.answered.get_or_init(|| id.to_owned());
	}
}

/// Says how to correct a refused choice. `None` for any other refusal.
pub(crate) fn refusal(status: StatusCode, body: Option<&Value>) -> Option<&'static str> {
	match (status, body?["error"].as_str()?) {
		(StatusCode::BAD_REQUEST, "commander_required") => Some(
			"commander_required: there are several commanders; name one with the commander argument (see list_commanders)",
		),
		(StatusCode::NOT_FOUND, "unknown_commander") => {
			Some("unknown_commander: list_commanders gives the IDs")
		}
		(StatusCode::SERVICE_UNAVAILABLE, "commander_unavailable") => {
			Some("commander_unavailable: this commander's data can't be opened")
		}
		_ => None,
	}
}

/// Adds the argument to the tools that read a commander's data.
pub(crate) fn describe(router: &mut ToolRouter<Bridge>) {
	for (name, route) in &mut router.map {
		if PUBLIC.contains(&name.as_ref()) {
			continue;
		}
		let schema = Arc::make_mut(&mut route.attr.input_schema);
		let properties = schema.entry("properties").or_insert_with(|| json!({}));
		properties[ARGUMENT] = json!({
			"type": "string",
			"description": "ID of the commander to ask about, from list_commanders. Needed only if there are several and none is configured.",
		});
	}
}

/// Takes the argument away, because the tools refuse what they don't know.
pub(crate) fn take_argument(
	request: &mut CallToolRequestParams,
) -> Result<Option<CommanderId>, ErrorData> {
	if PUBLIC.contains(&request.name.as_ref()) {
		return Ok(None);
	}
	let Some(value) = request
		.arguments
		.as_mut()
		.and_then(|all| all.remove(ARGUMENT))
	else {
		return Ok(None);
	};
	match value {
		Value::Null => Ok(None),
		Value::String(id) => CommanderId::new(id).ok().map(Some).ok_or(()),
		_ => Err(()),
	}
	.map_err(|()| ErrorData::invalid_params("commander must be an ID from list_commanders", None))
}

/// Says in a result whom it is about.
pub(crate) fn name(result: &mut CallToolResult, commander: &str) {
	if result.is_error == Some(true) {
		return;
	}
	for block in &mut result.content {
		let object = block
			.as_text()
			.and_then(|text| serde_json::from_str::<Value>(&text.text).ok());
		if let Some(Value::Object(mut fields)) = object {
			fields.insert(ARGUMENT.into(), commander.into());
			*block = ContentBlock::text(Value::Object(fields).to_string());
		}
	}
}

impl Bridge {
	/// Adds the credential and the chosen commander.
	pub(crate) fn authorize(&self, request: RequestBuilder) -> RequestBuilder {
		let request = request.bearer_auth(self.token.expose_secret());
		match &self.commander.asked {
			Some(id) => request.query(&[(ARGUMENT, id.as_str())]),
			None => request,
		}
	}

	/// This bridge with the same choice, for a request of its own.
	pub(crate) fn anew(&self) -> Self {
		Self {
			commander: Choice::new(self.commander.asked.clone()),
			..self.clone()
		}
	}

	/// This bridge, but for routes that belong to no commander.
	pub(crate) fn for_everyone(&self) -> Self {
		Self {
			commander: Choice::default(),
			..self.clone()
		}
	}
}

#[tool_router(router = commander_router, vis = "pub(crate)")]
impl Bridge {
	#[tool(
		description = "List the commanders whose data Eddington has: the id to pass as the commander argument of other tools, the name that people use, and is_available, which is false if the commander's data can't be opened. default is the commander that a call without the argument is about; it is null if there are several commanders and none is configured, and then the argument is required.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn list_commanders(
		&self,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, ErrorData> {
		let operation = async {
			let mut value = self.for_everyone().get("/v1/commanders").await?;
			let list = value["commanders"].as_array();
			ensure!(list.is_some(), "the server listed no commanders");
			let only = match list.map(Vec::as_slice) {
				Some([only]) => only["id"].clone(),
				_ => Value::Null,
			};
			let asked = self.commander.asked.as_ref();
			value["default"] = asked.map_or(only, |id| json!(id));
			Ok(value)
		};
		json_result(tokio::select! {
			() = ctx.ct.cancelled() => Err(anyhow::anyhow!("request cancelled")),
			result = operation => result,
		})
	}
}

/// The refusal of a stream that did not open.
pub(crate) fn refused_stream(status: StatusCode, body: Option<&Value>) -> anyhow::Error {
	match refusal(status, body) {
		Some(message) => anyhow::Error::new(UpstreamStatus(status.as_u16())).context(message),
		None => UpstreamStatus(status.as_u16()).into(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn every_tool_takes_a_commander_or_is_public() {
		let router = Bridge::every_tool();
		let mut public = Vec::new();
		for (name, route) in &router.map {
			let schema = json!(route.attr.input_schema);
			if schema["properties"][ARGUMENT].is_null() {
				public.push(name.as_ref());
			} else {
				let required = schema["required"].as_array();
				assert!(required.is_none_or(|all| !all.contains(&json!(ARGUMENT))));
			}
		}
		public.sort_unstable();
		// A new tool that reads a commander's data must not be added here.
		assert_eq!(public, PUBLIC);
	}
}
