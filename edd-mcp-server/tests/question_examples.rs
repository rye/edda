//! Checks the documented examples of questions against the registered tools, with a
//! real MCP process and a synthetic API. No language model takes part.
#![expect(clippy::unwrap_used, reason = "a failed step fails the test")]
#[path = "support/questions.rs"]
mod questions;
mod support;
use anyhow::{Context, Result, ensure};
use axum::{
	Json, Router,
	extract::{Path, State},
	http::StatusCode,
	routing::post,
};
use edd_galaxy_search::{
	Around, BodyOrder, BodySearch, MarketOrder, MarketSearch, Side, StationSearch,
};
use questions::{Example, Outcome, examples};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
	collections::{BTreeMap, BTreeSet},
	fmt::Debug,
	sync::{Arc, Mutex},
};

const TOKEN: &str = "synthetic-question-reader-credential";
const GUIDE: &str = include_str!("../../docs/MCP-BRIDGE.md");

/// What the API answers next, and what it was asked last.
#[derive(Default)]
struct Exchange {
	response: Option<(StatusCode, Value)>,
	request: Option<(String, Value)>,
}

type Shared = Arc<Mutex<Exchange>>;

async fn api(
	State(shared): State<Shared>,
	Path(kind): Path<String>,
	Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
	let mut exchange = shared.lock().unwrap();
	exchange.request = Some((kind, body));
	let (status, body) = exchange.response.take().expect("an unexpected request");
	(status, Json(body))
}

/// Checks that the API was asked for just what the example says, with defaults for
/// the rest.
fn same<T>(sent: &Value, documented: &Value) -> Result<()>
where
	T: DeserializeOwned + PartialEq + Debug,
{
	let read = |value: &Value| T::deserialize(value).context(value.to_string());
	assert_eq!(read(sent)?, read(documented)?);
	Ok(())
}

#[tokio::test]
async fn documented_calls_reach_the_searches_and_keep_their_evidence() -> Result<()> {
	let shared = Shared::default();
	let app = Router::new()
		.route("/v1/galaxy/search/{kind}", post(api))
		.with_state(Arc::clone(&shared));
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
	let url = format!("http://{}", listener.local_addr()?);
	let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
	let token = support::TemporaryToken::new(TOKEN)?;
	let mut client = support::Client::start_at(&token.0, &url, None, &[]).await?;

	for example in examples()? {
		let name = &example.name;
		let status = StatusCode::from_u16(example.response.status)?;
		shared.lock().unwrap().response = Some((status, example.response.body.clone()));
		let call = json!({"name": example.tool, "arguments": example.arguments});
		let result = client.request("tools/call", call).await?;
		let request = shared.lock().unwrap().request.take();
		let (kind, sent) = request.with_context(|| format!("{name}: {result}"))?;
		assert_eq!(example.tool, format!("galaxy_{kind}"), "{name}");
		match kind.as_str() {
			"markets" => same::<Around<MarketSearch>>(&sent, &example.arguments)?,
			"stations" => same::<Around<StationSearch>>(&sent, &example.arguments)?,
			"bodies" => same::<Around<BodySearch>>(&sent, &example.arguments)?,
			_ => anyhow::bail!("{name} uses another search: {kind}"),
		}
		assert_eq!(Outcome::of(&result)?, example.outcome, "{name}");
		if status.is_success() {
			let text = result["content"][0]["text"].as_str().context("no text")?;
			let answer: Value = serde_json::from_str(text)?;
			assert_eq!(answer, example.response.body, "{name}");
		}
	}

	// A condition without a filter is refused before anything is asked, so it can't
	// get lost on the way.
	let wrong = json!({"name": "galaxy_stations", "arguments": {
		"near_system": "Sol", "filter": {"services": ["repair"], "free_pads": 1}}});
	let refused = client.request("tools/call", wrong).await;
	let text = match &refused {
		Ok(result) => {
			ensure!(result["isError"] == true, "{result}");
			result.to_string()
		}
		Err(error) => format!("{error:#}"),
	};
	ensure!(text.contains("free_pads"), "{text}");
	assert_eq!(shared.lock().unwrap().request, None);

	client.close().await?;
	task.abort();
	Ok(())
}

fn named(name: &str) -> Example {
	let mut all = examples().unwrap().into_iter();
	all.find(|example| example.name == name).unwrap()
}

/// The numbers at a pointer in every row.
fn column(example: &Example, pointer: &str) -> Vec<f64> {
	let rows = example.response.body["rows"].as_array().unwrap().iter();
	rows.map(|row| row.pointer(pointer).unwrap().as_f64().unwrap())
		.collect()
}

#[test]
fn the_three_questions_ask_for_the_right_side_place_and_order() {
	let sell = named("sell_platinum_from_sol");
	let search: Around<MarketSearch> = serde_json::from_value(sell.arguments.clone()).unwrap();
	assert_eq!(search.filter.commodity.as_deref(), Some("platinum"));
	assert_eq!(search.filter.side, Side::Sell);
	assert_eq!(search.filter.order, MarketOrder::Price);
	assert_eq!(search.near_system.as_deref(), Some("Sol"));
	let prices = column(&sell, "/sell_price");
	assert!(prices.len() > 1 && prices.is_sorted_by(|a, b| a >= b));
	assert!(column(&sell, "/demand").iter().all(|&tons| tons >= 1.0));

	let repair = named("nearest_repair");
	let search: Around<StationSearch> = serde_json::from_value(repair.arguments.clone()).unwrap();
	assert_eq!(search.filter.services, ["repair"]);
	assert_eq!(search.near_system.as_deref(), Some("Sol"));
	assert_eq!(search.radius_ly, Some(30.0));
	let distances = column(&repair, "/distance_ly");
	assert!(distances.len() > 1 && distances.is_sorted());
	assert!(distances.iter().all(|&distance| distance <= 30.0));

	let water = named("valuable_water_worlds");
	let search: Around<BodySearch> = serde_json::from_value(water.arguments.clone()).unwrap();
	assert_eq!(search.filter.classes, ["water_world"]);
	assert_eq!(search.filter.order, BodyOrder::Value);
	assert_eq!(search.radius_ly, Some(500.0));
	// The question names no start, so the call doesn't either.
	assert_eq!((search.center, search.near_system), (None, None));
	assert_eq!(
		water.response.body["center_context"]["kind"],
		"last_confirmed_commander"
	);
	let values = column(&water, "/value_cr");
	assert!(values.len() > 1 && values.is_sorted_by(|a, b| a >= b));
	assert!(!column(&water, "/distance_ly").is_sorted());
}

/// Every value in some arguments by its pointer.
fn leaves(value: &Value, at: &str, into: &mut BTreeMap<String, Value>) {
	if let Some(fields) = value.as_object() {
		for (name, value) in fields {
			leaves(value, &format!("{at}/{name}"), into);
		}
	} else {
		into.insert(at.to_owned(), value.clone());
	}
}

#[test]
fn a_follow_up_changes_only_what_the_player_changed() {
	let mut follow_ups = 0;
	for example in examples().unwrap() {
		let Some(before) = &example.follows else {
			assert!(example.changed.is_empty(), "{}", example.name);
			continue;
		};
		let before = named(before);
		assert_eq!(example.tool, before.tool, "{}", example.name);
		let [mut old, mut new] = [BTreeMap::new(), BTreeMap::new()];
		leaves(&before.arguments, "", &mut old);
		leaves(&example.arguments, "", &mut new);
		let pointers: BTreeSet<_> = old.keys().chain(new.keys()).collect();
		let changed: Vec<_> = pointers
			.into_iter()
			.filter(|&pointer| old.get(pointer) != new.get(pointer))
			.cloned()
			.collect();
		assert_eq!(changed, example.changed, "{}", example.name);
		assert_eq!(changed.len(), 1, "{}", example.name);
		follow_ups += 1;
	}
	assert!(follow_ups > 0);
}

/// Whether a reply words a value of a response, up to rounding a time to its day.
fn words(value: &Value, wording: &str) -> bool {
	match value {
		Value::Number(number) => wording.replace(',', "").parse().ok() == number.as_f64(),
		Value::String(text) => text == wording || text.starts_with(&format!("{wording}T")),
		_ => false,
	}
}

#[test]
fn replies_give_the_evidence_and_its_limits() {
	let mut outcomes = Vec::new();
	for example in examples().unwrap() {
		let (name, body) = (&example.name, &example.response.body);
		for (pointer, wording) in &example.cites {
			let value = body
				.pointer(pointer)
				.unwrap_or_else(|| panic!("{name}: {pointer}"));
			assert!(words(value, wording), "{name}: {value} is not {wording}");
			assert!(example.reply.contains(wording), "{name}: {wording}");
		}
		// Every row in a reply comes with the time of the report.
		let time = match example.tool.as_str() {
			"galaxy_markets" => "market_at",
			"galaxy_stations" => "docked_at",
			_ => "scanned_at",
		};
		for (row, _) in body["rows"].as_array().into_iter().flatten().enumerate() {
			if example.cites.contains_key(&format!("/rows/{row}/name")) {
				let time = format!("/rows/{row}/{time}");
				assert!(example.cites.contains_key(&time), "{name}: {time}");
			}
		}
		if matches!(
			example.outcome,
			Outcome::Partial | Outcome::PartialEmpty | Outcome::CompleteEmpty
		) {
			assert!(
				example.cites.contains_key("/searched_radius_ly"),
				"{name} does not say how far the search got"
			);
		}
		outcomes.push(example.outcome);
	}
	for outcome in [
		Outcome::Complete,
		Outcome::CompleteEmpty,
		Outcome::Partial,
		Outcome::PartialEmpty,
		Outcome::TimedOut,
		Outcome::NeedsStart,
	] {
		assert!(outcomes.contains(&outcome), "no example is {outcome:?}");
	}
}

/// Text without its line breaks and quotation marks of Markdown.
fn flat(text: &str) -> String {
	let lines = text.lines().map(|line| line.trim_start_matches("> "));
	lines
		.flat_map(str::split_whitespace)
		.collect::<Vec<_>>()
		.join(" ")
}

#[test]
fn the_guide_has_the_same_examples() {
	let calls: Vec<Value> = GUIDE
		.split("```json\n")
		.skip(1)
		.filter_map(|rest| serde_json::from_str(rest.split("```").next()?).ok())
		.collect();
	let guide = flat(GUIDE);
	for example in examples().unwrap() {
		let name = &example.name;
		let call = json!({"name": example.tool, "arguments": example.arguments});
		assert!(calls.contains(&call), "{name}: {call}");
		assert!(guide.contains(&example.question), "{name}");
		assert!(
			guide.contains(&flat(&example.reply)),
			"{name}: {}",
			example.reply
		);
	}
}
