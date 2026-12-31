//! Finding what another store knows that this one does not.
use super::Writer;
use crate::{
	names::Names,
	rows::{Batch, Table},
	send,
};
use anyhow::{Context, Result};
use edd_galaxy_model::report::SystemReport;
use sqlx::Connection;

/// How the values of one column differ from what reports say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Difference {
	/// The table and column, or `(row)` for rows that are missing.
	pub column: String,
	/// Values that the reports have.
	pub compared: i64,
	/// Those that the store has differently or not at all. For times, only those
	/// that are later in the reports. Differences are normal, because a newer report
	/// can have replaced the value.
	pub different: i64,
	/// Those of the different ones that no newer report explains, because the stored row is
	/// missing or not newer. They can be errors. The rows of some tables have no time, for
	/// example those of rings and markets, and count as not newer.
	pub unexplained: i64,
	/// One of the unexplained differences: the key of the row, and the reported and the
	/// stored value, both cut short. `None` if there is none.
	pub example: Option<String>,
}

/// Tables with their keys, and the column that dates a row.
const TABLES: [(Table, &[&str], Option<&str>); 9] = [
	(Table::System, &["address"], Some("updated_at")),
	(
		Table::Body,
		&["system_address", "body_id"],
		Some("scanned_at"),
	),
	(Table::Ring, &["system_address", "body_id", "ordinal"], None),
	(
		Table::BodySignal,
		&["system_address", "body_id", "ring", "signal"],
		None,
	),
	(Table::Station, &["id"], Some("updated_at")),
	(Table::Market, &["station_id", "commodity_id"], None),
	(
		Table::SystemFaction,
		&["system_address", "faction_id"],
		None,
	),
	(
		Table::SystemConflict,
		&["system_address", "first_faction", "second_faction"],
		None,
	),
	(Table::SystemPower, &["system_address", "power"], None),
];

impl Writer {
	/// Compares reports with what is stored, and stores nothing.
	///
	/// # Errors
	/// Returns an error if a statement fails.
	pub async fn compare(&mut self, mut reports: Vec<SystemReport>) -> Result<Vec<Difference>> {
		self.place_rings(&mut reports).await?;
		let mut tx = self.db.begin().await?;
		self.names.resolve(&mut tx, &mut reports).await?;
		let mut batch = Batch::new();
		for report in &reports {
			batch.add(report, &self.names);
		}
		let mut differences = Vec::new();
		for (table, key, time) in TABLES {
			let columns = table.columns().join(", ");
			let stage = format!("stage_{} ({columns})", table.name());
			send(&mut tx, &stage, batch.rows(table)).await?;
			let found: Vec<(String, i64, i64, i64, Option<String>)> =
				sqlx::query_as(sqlx::AssertSqlSafe(statement(table, key, time)))
					.fetch_all(&mut *tx)
					.await
					.with_context(|| format!("failed to compare {}", table.name()))?;
			differences.extend(found.into_iter().map(
				|(column, compared, different, unexplained, example)| Difference {
					column,
					compared,
					different,
					unexplained,
					example,
				},
			));
		}
		tx.rollback().await?;
		// The names that were new are gone again.
		self.names = Names::default();
		Ok(differences)
	}
}

fn statement(table: Table, key: &[&str], time: Option<&str>) -> String {
	let name = table.name();
	let newer = time.map_or("false".into(), |time| format!("t.{time} > s.{time}"));
	let values: Vec<_> = table
		.columns()
		.iter()
		.filter(|column| !key.contains(column) && !column.ends_with("_source"))
		.map(|column| {
			let different = if column.ends_with("_at") {
				format!("t.{column} IS NULL OR t.{column} < s.{column}")
			} else {
				format!("t.{column} IS DISTINCT FROM s.{column}")
			};
			format!(
				"('{column}', t.{first} IS NOT NULL AND s.{column} IS NOT NULL, {different},
					s.{column}::text, t.{column}::text)",
				first = key[0],
			)
		})
		.chain([format!("('(row)', true, t.{} IS NULL, NULL, NULL)", key[0])])
		.collect();
	format!(
		"SELECT '{name}.' || c.name AS column, count(*) AS compared,
			count(*) FILTER (WHERE c.different) AS different,
			count(*) FILTER (WHERE c.different AND ({newer}) IS NOT TRUE) AS unexplained,
			min(concat_ws(' ', {key}, 'reported', left(c.reported, 60), 'stored', left(c.stored, 60)))
				FILTER (WHERE c.different AND ({newer}) IS NOT TRUE) AS example
		FROM stage_{name} AS s LEFT JOIN galaxy.{name} AS t ON {matches}
		CROSS JOIN LATERAL (VALUES {values}) AS c (name, known, different, reported, stored)
		WHERE c.known GROUP BY c.name ORDER BY c.name",
		key = key
			.iter()
			.map(|key| format!("s.{key}"))
			.collect::<Vec<_>>()
			.join(", "),
		matches = key
			.iter()
			.map(|key| format!("s.{key} = t.{key}"))
			.collect::<Vec<_>>()
			.join(" AND "),
		values = values.join(",\n"),
	)
}
