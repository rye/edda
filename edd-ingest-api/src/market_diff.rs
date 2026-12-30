//! Compares two private immutable market snapshots of the same market.
//!
//! Both sides are retained observations. Defaults follow the listing order of
//! `market_history`: newest reported game timestamp first, ties broken by
//! snapshot ID.
use crate::market_history::{History, canonical_market_id, valid_id};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Market.json item fields compared, with their reported names.
const FIELDS: [(&str, &str); 4] = [
	("Stock", "stock"),
	("Demand", "demand"),
	("BuyPrice", "buy_price"),
	("SellPrice", "sell_price"),
];
const MAX_FILTERS: usize = 64;
const MAX_FILTER_CHARS: usize = 100;
const CAVEAT: &str = "Both sides are retained historical observations identified by their original game timestamps and snapshot IDs, not live prices. Rows are matched by exact commodity Name. Unchanged rows are omitted unless include_unchanged is true; min_change applies to changed rows only, and added or removed commodities are always reported.";

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Query {
	pub market_id: Option<String>,
	pub from: Option<String>,
	pub to: Option<String>,
	/// Comma-separated commodity names, matched case-insensitively against
	/// the symbol, `Name` or `Name_Localised`.
	pub commodities: Option<String>,
	pub min_change: Option<u64>,
	pub include_unchanged: Option<bool>,
	pub offset: Option<usize>,
	pub limit: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
	Invalid,
	NotFound,
	DifferentMarkets,
	Unreadable,
}

impl Refusal {
	pub(crate) fn code(&self) -> &'static str {
		match self {
			Self::Invalid => "invalid_market_diff_query",
			Self::NotFound => "market_snapshot_not_found",
			Self::DifferentMarkets => "different_markets",
			Self::Unreadable => "market_snapshot_unreadable",
		}
	}
}

fn market_of(entry: &Value) -> Option<&str> {
	entry["market_id"].as_str()
}

fn id_of(entry: &Value) -> Option<&str> {
	entry["snapshot_id"].as_str()
}

fn filters(raw: Option<&str>) -> Result<Option<BTreeSet<String>>, Refusal> {
	let Some(raw) = raw else {
		return Ok(None);
	};
	let mut names = BTreeSet::new();
	for (index, name) in raw.split(',').enumerate() {
		let name = name.trim();
		if index >= MAX_FILTERS || name.is_empty() || name.chars().count() > MAX_FILTER_CHARS {
			return Err(Refusal::Invalid);
		}
		names.insert(name.to_lowercase());
	}
	Ok(Some(names))
}

/// The bare commodity symbol of a game name such as `$platinum_name;`.
fn symbol(name: &str) -> &str {
	let name = name.strip_prefix('$').unwrap_or(name);
	name.strip_suffix("_name;").unwrap_or(name)
}

fn matches(filter: Option<&BTreeSet<String>>, name: &str, row: &Value) -> bool {
	let Some(filter) = filter else {
		return true;
	};
	let localised = row["Name_Localised"].as_str().unwrap_or_default();
	[symbol(name), name, localised]
		.iter()
		.any(|candidate| !candidate.is_empty() && filter.contains(&candidate.to_lowercase()))
}

/// Commodity rows by exact `Name`. Duplicate names make the snapshot ambiguous.
fn rows(content: &Value) -> Result<BTreeMap<&str, &Value>, Refusal> {
	let mut rows = BTreeMap::new();
	let items = content["Items"].as_array().ok_or(Refusal::Unreadable)?;
	for item in items {
		let name = item["Name"]
			.as_str()
			.filter(|name| !name.trim().is_empty())
			.ok_or(Refusal::Unreadable)?;
		if rows.insert(name, item).is_some() {
			return Err(Refusal::Unreadable);
		}
	}
	Ok(rows)
}

fn integer(value: &Value) -> Option<i128> {
	value
		.as_i64()
		.map(i128::from)
		.or_else(|| value.as_u64().map(i128::from))
}

/// An exact JSON integer, or a decimal string beyond the 64-bit JSON range.
fn exact(change: i128) -> Value {
	i64::try_from(change)
		.map(Value::from)
		.or_else(|_| u64::try_from(change).map(Value::from))
		.unwrap_or_else(|_| Value::from(change.to_string()))
}

/// What became of a commodity between two snapshots.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Change {
	Added,
	Changed,
	Removed,
	Unchanged,
}

/// One commodity's comparison and its largest exact integer change, or none
/// when a difference cannot be measured as an integer.
struct Row {
	status: Change,
	largest: Option<u128>,
	view: Value,
}

fn compare(name: &str, before: Option<&Value>, after: Option<&Value>) -> Row {
	let label = after
		.or(before)
		.and_then(|row| row.get("Name_Localised"))
		.cloned()
		.unwrap_or(Value::Null);
	let mut view = Map::new();
	view.insert("name".into(), json!(name));
	view.insert("name_localised".into(), label);
	let mut differs = false;
	let mut largest = None;
	let mut unmeasured = false;
	for (field, key) in FIELDS {
		let old = before.and_then(|row| row.get(field)).cloned();
		let new = after.and_then(|row| row.get(field)).cloned();
		let change = match (
			old.as_ref().and_then(integer),
			new.as_ref().and_then(integer),
		) {
			(Some(old), Some(new)) => Some(new - old),
			_ => None,
		};
		if old != new {
			differs = true;
			unmeasured |= change.is_none();
		}
		if let Some(change) = change {
			largest = largest.max(Some(change.unsigned_abs()));
		}
		view.insert(
			key.into(),
			json!({"before": old, "after": new, "change": change.map(exact)}),
		);
	}
	let status = match (before, after) {
		(None, _) => Change::Added,
		(_, None) => Change::Removed,
		_ if differs => Change::Changed,
		_ => Change::Unchanged,
	};
	view.insert("status".into(), json!(status));
	Row {
		status,
		// A field that appeared, disappeared or is not an integer always counts.
		largest: if unmeasured { None } else { largest },
		view: Value::Object(view),
	}
}

/// The resolved comparison: market, its snapshots newest first, and both sides.
struct Selection<'a> {
	market_id: String,
	ordered: Vec<&'a Value>,
	from: Option<&'a Value>,
	to: Option<&'a Value>,
}

/// Resolves explicit snapshots, or defaults in listing order, for one market.
fn select<'a>(history: &'a History, query: &Query) -> Result<Selection<'a>, Refusal> {
	let entry = |id: &str| history.entry(id).ok_or(Refusal::NotFound);
	let market_id = match (&query.market_id, &query.to, &query.from) {
		(Some(id), _, _) => id.clone(),
		(None, Some(id), _) | (None, None, Some(id)) => {
			market_of(entry(id)?).ok_or(Refusal::Unreadable)?.to_owned()
		}
		(None, None, None) => return Err(Refusal::Invalid),
	};
	let same_market = |snapshot: Option<&Value>| match snapshot {
		Some(snapshot) if market_of(snapshot) != Some(market_id.as_str()) => {
			Err(Refusal::DifferentMarkets)
		}
		_ => Ok(()),
	};
	let ordered = history.ordered(&market_id);
	let to = match &query.to {
		Some(id) => Some(entry(id)?),
		None => ordered.first().copied(),
	};
	same_market(to)?;
	let from = match &query.from {
		Some(id) => Some(entry(id)?),
		None => to.and_then(|to| {
			let at = ordered.iter().position(|row| id_of(row) == id_of(to))?;
			ordered.get(at + 1).copied()
		}),
	};
	same_market(from)?;
	Ok(Selection {
		market_id,
		ordered,
		from,
		to,
	})
}

/// Compared rows that pass the filters, and counts of every matching commodity.
fn compare_rows(
	old: &BTreeMap<&str, &Value>,
	new: &BTreeMap<&str, &Value>,
	filter: Option<&BTreeSet<String>>,
	query: &Query,
	page: std::ops::Range<usize>,
) -> (BTreeMap<Change, usize>, usize, Vec<Value>) {
	let names: BTreeSet<&str> = old.keys().chain(new.keys()).copied().collect();
	let mut counts = BTreeMap::from([
		(Change::Added, 0),
		(Change::Changed, 0),
		(Change::Removed, 0),
		(Change::Unchanged, 0),
	]);
	let mut total = 0;
	let mut reported = Vec::new();
	for name in names {
		let (before, after) = (old.get(name).copied(), new.get(name).copied());
		if !matches(filter, name, after.or(before).unwrap_or(&Value::Null)) {
			continue;
		}
		let row = compare(name, before, after);
		*counts.entry(row.status).or_default() += 1;
		let keep = match row.status {
			Change::Unchanged => query.include_unchanged.unwrap_or(false),
			Change::Changed => query.min_change.is_none_or(|minimum| {
				row.largest
					.is_none_or(|largest| largest >= u128::from(minimum))
			}),
			Change::Added | Change::Removed => true,
		};
		if keep {
			if page.contains(&total) {
				reported.push(row.view);
			}
			total += 1;
		}
	}
	(counts, total, reported)
}

/// Compares two snapshots of one market, defaulting to the latest two.
pub(crate) fn diff(history: &History, query: &Query) -> Result<Value, Refusal> {
	let limit = query.limit.unwrap_or(50);
	let offset = query.offset.unwrap_or(0);
	if !(1..=100).contains(&limit)
		|| query
			.market_id
			.as_deref()
			.is_some_and(|id| !canonical_market_id(id))
		|| [&query.from, &query.to]
			.into_iter()
			.flatten()
			.any(|id| !valid_id(id))
	{
		return Err(Refusal::Invalid);
	}
	let filter = filters(query.commodities.as_deref())?;
	let selected = select(history, query)?;
	let selection = json!({
		"from": if query.from.is_some() { "explicit" } else { "preceding_to" },
		"to": if query.to.is_some() { "explicit" } else { "latest" },
	});
	let (from, to) = match (selected.from, selected.to) {
		(Some(from), Some(to)) if id_of(from) != id_of(to) => (from, to),
		(Some(_), Some(_)) if query.to.is_some() => return Err(Refusal::Invalid),
		(from, to) => {
			return Ok(json!({
				"status": "insufficient_history",
				"market_id": selected.market_id,
				"retained_snapshots": selected.ordered.len(),
				"from": from,
				"to": to,
				"selection": selection,
				"caveat": "The selected range has fewer than two distinct observations. Try a wider range or wait for another snapshot.",
			}));
		}
	};
	let load = |snapshot: &Value| {
		history
			.content(id_of(snapshot).ok_or(Refusal::Unreadable)?)
			.map_err(|error| {
				crate::failure::log_cause(Refusal::Unreadable.code(), error);
				Refusal::Unreadable
			})
	};
	let (old, new) = (load(from)?, load(to)?);
	let (counts, total, page) = compare_rows(
		&rows(&old)?,
		&rows(&new)?,
		filter.as_ref(),
		query,
		offset..offset.saturating_add(limit),
	);
	Ok(json!({
		"status": "compared",
		"market_id": selected.market_id,
		"from": from,
		"to": to,
		"selection": selection,
		"filters": {
			"commodities": filter,
			"min_change": query.min_change,
			"include_unchanged": query.include_unchanged.unwrap_or(false),
		},
		"counts": counts,
		"commodities": page,
		"total": total,
		"offset": offset,
		"has_more": offset.saturating_add(page.len()) < total,
		"caveat": CAVEAT,
	}))
}

#[cfg(test)]
#[path = "market_diff_tests.rs"]
mod tests;
