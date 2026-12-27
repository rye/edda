#![allow(dead_code, reason = "each test uses part of this module")]
//! Examples of how to get from a player's question to a typed search and back. The
//! places and reports in them are made up.
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Example {
	pub name: String,
	/// What the player says.
	pub question: String,
	/// The example that this one goes on from.
	pub follows: Option<String>,
	/// JSON pointers to the only arguments that differ from that example.
	#[serde(default)]
	pub changed: Vec<String>,
	pub tool: String,
	pub arguments: Value,
	/// Whether the search itself gives this response for the made-up galaxy. Running
	/// out of time cannot be arranged there.
	pub reproducible: bool,
	pub response: Response,
	pub outcome: Outcome,
	/// What an assistant could say.
	pub reply: String,
	/// How the reply words the facts at these JSON pointers of the response.
	#[serde(default)]
	pub cites: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Response {
	pub status: u16,
	pub body: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
	/// The rows are all or the best of the whole radius.
	Complete,
	/// Nothing matching was reported within the whole radius.
	CompleteEmpty,
	/// The time ran out, so the rows cover only a part of the radius.
	Partial,
	/// The time ran out before there was any row. That says nothing of the rest.
	PartialEmpty,
	/// There is no answer at all.
	TimedOut,
	/// The player has to say where to start.
	NeedsStart,
}

impl Outcome {
	/// Tells apart what the result of a tool means, from nothing but the result.
	pub(crate) fn of(result: &Value) -> Result<Self> {
		let text = result["content"][0]["text"]
			.as_str()
			.context("a result without text")?;
		if result["isError"] == true {
			return if text.contains("center_unavailable") {
				Ok(Self::NeedsStart)
			} else if text.contains("galaxy_query_timeout") {
				Ok(Self::TimedOut)
			} else {
				anyhow::bail!("another failure: {text}")
			};
		}
		let answer: Value = serde_json::from_str(text)?;
		let is_empty = answer["rows"].as_array().context("no rows")?.is_empty();
		let is_complete = answer["search_complete"]
			.as_bool()
			.context("no search_complete")?;
		Ok(match (is_complete, is_empty) {
			(true, false) => Self::Complete,
			(true, true) => Self::CompleteEmpty,
			(false, false) => Self::Partial,
			(false, true) => Self::PartialEmpty,
		})
	}
}

pub(crate) fn examples() -> Result<Vec<Example>> {
	Ok(serde_json::from_str(include_str!(
		"../fixtures/question-examples.json"
	))?)
}
