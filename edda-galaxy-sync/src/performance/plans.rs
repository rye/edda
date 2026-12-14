//! Estimated plans of slow statements.
//!
//! The text in `pg_stat_statements` cannot be planned faithfully: it replaces
//! constants such as `world = 'live'` with parameters, so partial and
//! expression indexes no longer match and the plan shows sequential scans that
//! never happen. The original text a session sent is planned instead, and only
//! when an Edda process sent it under the collector's own login. The plan is
//! generic and never executed.
use super::{
	activity::Original,
	scrub::{Quoting, is_single_plannable_statement, scrub},
};
use anyhow::{Context, Result};
use serde_json::{Map, Value};
use sqlx::{Connection, Executor, PgConnection, Row};

/// Nodes kept from one plan.
const NODES: usize = 64;
/// Stored plans stay well under the column's 32 KiB check, which counts the
/// spaces PostgreSQL adds.
const PLAN_BYTES: usize = 24 * 1024;

pub(super) const NO_TEXT: &str = "No plan: the statement's original text was not seen in a session sample. Very short statements are easily missed.";
pub(super) const AD_HOC: &str = "No plan: only ad hoc sessions were seen running this statement.";
pub(super) const TRUNCATED: &str =
	"No plan: the server cut the statement's text. Raise track_activity_query_size.";
const NOT_PLANNABLE: &str =
	"No plan: this is not a single SELECT, INSERT, UPDATE, DELETE, MERGE or WITH statement.";
const OTHER_LOGIN: &str = "No plan: another login runs this statement. Only statements of the collector's own login are planned.";
const LOGGED: &str = "No plan: the collector's login may not set log_min_messages, so a failed EXPLAIN could write the statement's values to the server log.";

/// The outcome of one planning attempt: a reduced plan, or why there is none.
pub(super) async fn plan(
	db: &mut PgConnection,
	original: &Original,
) -> Result<Result<Value, String>> {
	if !is_single_plannable_statement(&original.text) {
		return Ok(Err(NOT_PLANNABLE.into()));
	}
	let mut tx = db.begin().await?;
	tx.execute(
		"SET /* edda-performance */ TRANSACTION READ ONLY; SET LOCAL statement_timeout = '2s'; SET LOCAL lock_timeout = '250ms'",
	)
	.await?;
	// Planning evaluates immutable functions. SET ROLE would not contain one
	// written by another login, because the function can undo it.
	let same: bool =
		sqlx::query_scalar("SELECT /* edda-performance */ current_user = $1 AND session_user = $1")
			.bind(&original.role)
			.fetch_one(&mut *tx)
			.await?;
	let outcome = if !same {
		Ok(Err(OTHER_LOGIN.into()))
	} else if let Err(error) = silence(&mut tx).await {
		refused(error, LOGGED.into())
	} else {
		// The extended protocol would resolve `$1` as a parameter to bind, which
		// EXPLAIN (GENERIC_PLAN) exists to avoid, so this uses the simple one.
		let sql = format!(
			"EXPLAIN /* edda-performance */ (GENERIC_PLAN, VERBOSE, FORMAT JSON) {}",
			original.text
		);
		match (&mut *tx).fetch_one(sql.as_str()).await {
			Ok(row) => {
				let plan: Value = row.try_get(0)?;
				Ok(Ok(
					reduced(&plan).context("unexpected EXPLAIN output shape")?
				))
			}
			Err(error) => {
				let code = super::sqlstate(&error).unwrap_or_default();
				refused(
					error,
					format!("No plan: the server could not plan the statement (SQLSTATE {code})."),
				)
			}
		}
	};
	tx.rollback().await?;
	outcome
}

/// An error the server reported is a reason to store; anything else means the
/// connection is unusable.
fn refused(error: sqlx::Error, note: String) -> Result<Result<Value, String>> {
	if error.as_database_error().is_some() {
		Ok(Err(note))
	} else {
		Err(error.into())
	}
}

/// The server logs the text of a statement that fails, and its error message
/// can quote a value. Both stay out of the log for the rest of the transaction.
async fn silence(db: &mut PgConnection) -> sqlx::Result<()> {
	db.execute(
		"SET /* edda-performance */ LOCAL log_min_error_statement = 'panic'; SET LOCAL log_min_messages = 'panic'",
	)
	.await?;
	Ok(())
}

/// Keeps the plan's structure, estimates and scrubbed conditions. Conditions
/// are shortened, then dropped, until the result fits.
fn reduced(explain: &Value) -> Option<Value> {
	let root = explain.get(0)?.get("Plan")?;
	[512, 128, 0].into_iter().find_map(|condition_bytes| {
		let mut nodes = NODES;
		let plan = node(root, condition_bytes, &mut nodes)?;
		(plan.to_string().len() <= PLAN_BYTES).then_some(plan)
	})
}

fn node(source: &Value, condition_bytes: usize, nodes: &mut usize) -> Option<Value> {
	*nodes = nodes.checked_sub(1)?;
	let text = |name: &str| source.get(name).and_then(Value::as_str);
	let mut out = Map::new();
	out.insert("node".into(), text("Node Type")?.into());
	if let Some(relation) = text("Relation Name") {
		let name = match text("Schema") {
			Some(schema) => format!("{schema}.{relation}"),
			None => relation.to_owned(),
		};
		out.insert("relation".into(), name.into());
	}
	for (name, key) in [
		("Index Name", "index"),
		("Join Type", "join"),
		("Operation", "operation"),
		("Function Name", "function"),
		("CTE Name", "cte"),
		("Subplan Name", "subplan"),
	] {
		if let Some(value) = text(name) {
			out.insert(key.into(), value.into());
		}
	}
	for (name, key) in [("Plan Rows", "rows"), ("Total Cost", "cost")] {
		if let Some(value) = source.get(name).filter(|value| value.is_number()) {
			out.insert(key.into(), value.clone());
		}
	}
	if condition_bytes > 0 {
		for (name, key) in [
			("Index Cond", "index_condition"),
			("Recheck Cond", "recheck_condition"),
			("Hash Cond", "hash_condition"),
			("Merge Cond", "merge_condition"),
			("TID Cond", "tid_condition"),
			("Join Filter", "join_filter"),
			("One-Time Filter", "one_time_filter"),
			("Filter", "filter"),
		] {
			if let Some(value) = text(name) {
				// The collector's session has standard_conforming_strings on.
				out.insert(
					key.into(),
					scrub(value, Quoting::Standard, condition_bytes).into(),
				);
			}
		}
	}
	let children: Vec<_> = source
		.get("Plans")
		.and_then(Value::as_array)
		.into_iter()
		.flatten()
		.map_while(|child| node(child, condition_bytes, nodes))
		.collect();
	if !children.is_empty() {
		out.insert("plans".into(), children.into());
	}
	Some(Value::Object(out))
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn the_reduced_plan_keeps_structure_and_drops_values() {
		let explain = json!([{
			"Plan": {
				"Node Type": "Nested Loop", "Join Type": "Inner", "Plan Rows": 5, "Total Cost": 12.5,
				"Output": ["'secret'::text"], "Join Filter": "(a.id = 42)",
				"Plans": [{
					"Node Type": "Index Scan", "Schema": "s", "Relation Name": "t", "Alias": "a",
					"Index Name": "t_live", "Index Cond": "((a.name)::text = 'secret'::text)",
				}],
			},
			"Query Identifier": 1,
		}]);
		assert_eq!(
			reduced(&explain).unwrap(),
			json!({
				"node": "Nested Loop", "join": "Inner", "rows": 5, "cost": 12.5,
				"join_filter": "(a.id = ?)",
				"plans": [{
					"node": "Index Scan", "relation": "s.t", "index": "t_live",
					"index_condition": "((a.name)::text = ?::text)",
				}],
			})
		);
		assert!(reduced(&json!([])).is_none());
	}

	#[test]
	fn large_plans_are_bounded() {
		let leaf = |index: usize| {
			json!({
				"Node Type": "Seq Scan", "Relation Name": format!("partition_{index}"),
				"Filter": format!("({})", "column_name IS NOT NULL AND ".repeat(200)),
			})
		};
		let explain = json!([{"Plan": {
			"Node Type": "Append", "Plans": (0..500).map(leaf).collect::<Vec<_>>(),
		}}]);
		let plan = reduced(&explain).unwrap();
		assert!(plan.to_string().len() <= PLAN_BYTES);
		assert_eq!(plan["plans"].as_array().unwrap().len(), NODES - 1);
	}
}
