//! The coverage snapshot that the dashboard shows for the whole galaxy. An
//! explorer tile build has already read every system, so it stores the summary
//! too, and no page has to count anything.
use crate::{
	coverage,
	database::{Connection, archives, coverage as stored},
	scope, spansh_chain,
};
use anyhow::Result;
use edd_galaxy::explorer::{
	AGE_MONTHS, AgeEdges, PARTITION_LEVEL, ROOT_EDGE, ROOT_X0, ROOT_Z0, Summary,
};
use serde_json::{Value, json};
use std::path::Path;

/// Version 3: the cells of the grid are cells of the explorer's level-2 tiles, and
/// ages use the explorer's calendar-month edges.
const SCHEMA: u32 = 3;
const GRID_LEVEL: u8 = 2;
/// Level-2 cells in one level-5 cell, which is the size in a partition's summary.
const SHIFT: u8 = PARTITION_LEVEL - 1 - GRID_LEVEL;
pub(crate) struct Counts {
	pub(crate) systems: u64,
	pub(crate) populated: u64,
	pub(crate) population_unknown: u64,
}

/// Adds a partition's level-5 cells to the cells of the grid.
pub(crate) fn add(cells: &mut Summary, partition: &Summary) {
	for (&(x, z), sum) in partition {
		cells
			.entry((x >> SHIFT, z >> SHIFT))
			.or_default()
			.merge(sum);
	}
}

/// The grid, cropped to the cells that have systems.
fn grid(cells: &Summary) -> Value {
	let x = || cells.keys().map(|&(x, _)| x);
	let z = || cells.keys().map(|&(_, z)| z);
	let (Some(west), Some(east), Some(south), Some(north)) =
		(x().min(), x().max(), z().min(), z().max())
	else {
		return Value::Null;
	};
	let cell_ly = ROOT_EDGE / f64::from(64u32 << GRID_LEVEL);
	let mut sorted: Vec<_> = cells.iter().collect();
	sorted.sort_by_key(|&(&(x, z), _)| (z, x));
	let cells: Vec<Value> = sorted
		.into_iter()
		.map(|(&(x, z), sum)| {
			json!([
				x - west,
				z - south,
				sum.systems(),
				sum.populated(),
				sum.ages()
			])
		})
		.collect();
	json!({
		"cell_ly": cell_ly,
		"origin_x": ROOT_X0 + f64::from(west) * cell_ly,
		"origin_z": ROOT_Z0 + f64::from(south) * cell_ly,
		"width": east - west + 1,
		"height": north - south + 1,
		"cells": cells,
	})
}

/// When EDDN observations were made. The single observations are not kept, so the
/// days of live observations come from the previous snapshot. Days of archives
/// that were read since then come from their receipts.
async fn evidence(db: &mut Connection) -> Result<Value> {
	let previous = stored::previous_evidence(db).await?;
	let receipts = archives::span(db).await?;
	Ok(merge_evidence(previous, receipts))
}

fn merge_evidence(
	previous: Option<(Option<Value>, String)>,
	(first, last): (Option<String>, Option<String>),
) -> Value {
	let (old, observed_at) = previous.map_or((Value::Null, None), |(old, at)| {
		(old.unwrap_or_default(), Some(at))
	});
	let source = |label: &str| {
		old["sources"]
			.as_array()
			.and_then(|sources| sources.iter().find(|s| s["label"] == label))
			.cloned()
	};
	let mut sources: Vec<Value> = source("EDDN live").into_iter().collect();
	let archives = source("EDDN archives");
	if let (Some(first), Some(last)) = (first, last) {
		// Both are UTC times in one format, so text order is time order.
		let old = |key: &str| archives.as_ref().and_then(|a| a[key].as_str());
		sources.push(json!({
			"label": "EDDN archives",
			"first_seen": old("first_seen").map_or(first.as_str(), |old| old.min(&first)),
			"last_seen": old("last_seen").map_or(last.as_str(), |old| old.max(&last)),
		}));
	} else {
		sources.extend(archives);
	}
	let days = old["eddn_days"].as_array().cloned().unwrap_or_default();
	// The time until which the days are complete.
	let days_until = match &old["days_until"] {
		Value::Null if days.is_empty() => Value::Null,
		Value::Null => json!(observed_at),
		until => until.clone(),
	};
	json!({"sources": sources, "eddn_days": days, "days_until": days_until})
}

/// Coverage of Spansh dumps that `root` has imported into its tables, if any.
fn spansh(root: &Path) -> Result<Option<Value>> {
	if !root.join("scope.json").try_exists()? || !spansh_chain::State::exists(root)? {
		return Ok(None);
	}
	let scope = scope::Scope::load(root)?;
	let intake = scope.intake();
	Ok(Some(spansh_chain::State::load(root, &intake)?.status()))
}

pub(crate) async fn snapshot(
	db: &mut Connection,
	root: &Path,
	edges: &AgeEdges,
	cells: &Summary,
	counts: Counts,
) -> Result<Value> {
	let (landmarks, people) = stored::landmarks_and_people(db, &coverage::LANDMARKS[..]).await?;
	let mut data = json!({
		"schema": SCHEMA,
		"age_reference": format!("{}T00:00:00Z", edges.midnight.format("%Y-%m-%d")),
		"age_months": AGE_MONTHS,
		"age_edges": edges.instants(),
		"systems": counts.systems,
		"populated": counts.populated,
		"population_unknown": counts.population_unknown,
		"people": people,
		"galaxy_grid": grid(cells),
		"landmarks": landmarks,
		"evidence": evidence(db).await?,
		"truncated": false,
	});
	match spansh(root) {
		Ok(Some(spansh)) => data["spansh_coverage"] = spansh,
		Ok(None) => {}
		// The tiles are worth publishing without it.
		Err(error) => eprintln!(
			"warning: the map tiles go without the times that the Spansh dumps cover: {error:#}"
		),
	}
	coverage::fit_snapshot(&mut data)?;
	Ok(data)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn evidence_is_carried_forward_and_extended_by_receipts() {
		assert_eq!(
			merge_evidence(None, (None, None)),
			json!({"sources": [], "eddn_days": [], "days_until": null})
		);
		let live = json!({"label": "EDDN live", "observations": 7, "first_seen": "2026-11-02T10:00:00.000000Z",
			"last_seen": "2026-11-04T09:00:00.000000Z"});
		let archives = json!({"label": "EDDN archives", "observations": 9,
			"first_seen": "2026-10-05T01:00:00.000000Z", "last_seen": "2026-10-20T02:00:00.000000Z"});
		let spansh = json!({"label": "Spansh dump", "observations": 100});
		let old = json!({"sources": [spansh, live, archives], "eddn_days": [["2026-11-02", 3], ["2026-11-04", 4]]});
		let at = "2026-11-04T12:00:00.000000Z";
		let first = merge_evidence(Some((Some(old), at.into())), (None, None));
		assert_eq!(
			first,
			json!({"sources": [live, archives], "eddn_days": [["2026-11-02", 3], ["2026-11-04", 4]], "days_until": at})
		);
		let receipts = (
			Some("2026-10-10T00:00:00.000000Z".into()),
			Some("2026-10-31T00:00:00.000000Z".into()),
		);
		let next = merge_evidence(
			Some((Some(first), "2026-12-01T00:00:00.000000Z".into())),
			receipts,
		);
		// The days are still complete only until the snapshot that counted them.
		assert_eq!(next["days_until"], at);
		assert_eq!(
			next["sources"],
			json!([live, {"label": "EDDN archives", "first_seen": "2026-10-05T01:00:00.000000Z",
				"last_seen": "2026-10-31T00:00:00.000000Z"}])
		);
	}
}
