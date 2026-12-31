//! What some reports added to the store, compared with it right before their merge.
//!
//! The rows that a merge can touch are copied into temporary tables before it, and
//! compared with the stored ones after it, in the same transaction. So this counts
//! what the rules did, and does not repeat them. docs/SPANSH-CONTRIBUTIONS.md
//! explains the numbers.
use crate::rows::{Group, Table};
use anyhow::{Context, Result};
use edd_galaxy_model::report::SystemReport;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use std::{collections::HashSet, fmt::Write, sync::LazyLock};

/// What became of the reports about one kind of thing. All but `observed` and
/// `changed_and_filled` exclude each other and add up to `observed`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changes {
	/// Reports, each about one system, body or station. The same thing counts again
	/// in another record.
	pub observed: u64,
	/// It was not stored before.
	pub new: u64,
	/// A stored value was replaced or removed.
	pub changed: u64,
	/// Those of the changed ones that also got a fact that was unknown.
	pub changed_and_filled: u64,
	/// It got a fact that was unknown, and nothing else changed but times.
	pub filled: u64,
	/// Only times or sources changed.
	pub refreshed: u64,
	/// No row changed.
	pub unchanged: u64,
	/// It is still not stored, because the report does not say where it is.
	pub not_stored: u64,
}

impl std::ops::AddAssign for Changes {
	fn add_assign(&mut self, rhs: Self) {
		self.observed += rhs.observed;
		self.new += rhs.new;
		self.changed += rhs.changed;
		self.changed_and_filled += rhs.changed_and_filled;
		self.filled += rhs.filled;
		self.refreshed += rhs.refreshed;
		self.unchanged += rhs.unchanged;
		self.not_stored += rhs.not_stored;
	}
}

/// What reports added to the store.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contribution {
	/// What became of the reports about systems.
	pub systems: Changes,
	/// What became of the reports about stars, planets, moons and other bodies.
	pub bodies: Changes,
	/// What became of the reports about stations.
	pub stations: Changes,
}

impl std::ops::AddAssign for Contribution {
	fn add_assign(&mut self, rhs: Self) {
		self.systems += rhs.systems;
		self.bodies += rhs.bodies;
		self.stations += rhs.stations;
	}
}

/// What a column says when it differs.
enum Fact {
	/// `NULL` means that nobody reported it.
	Value,
	/// The same, unless this time says that its group was reported. Then `NULL`
	/// means that there is none.
	Within(&'static str),
	/// `NULL` has a meaning too, so every difference is a change.
	Stated,
	/// When a group of facts was reported. The first time makes the group known,
	/// even if the group is empty.
	Group,
	/// When or by whom something was reported, which is no fact about it.
	Provenance,
}

fn fact(table: Table, column: &str) -> Fact {
	match (table, column) {
		(Table::System, "factions_at" | "power_at")
		| (Table::Body, "signals_at" | "genera_at")
		| (Table::Ring, "signals_at")
		| (Table::Station, "market_at" | "modules_at" | "ships_at") => Fact::Group,
		(Table::System, "updated_at" | "society_at" | "society_source")
		| (Table::Body, "scanned_at" | "scan_source")
		| (Table::Station, "updated_at" | "docked_at" | "placed_at" | "source" | "market_system") => {
			Fact::Provenance
		}
		(Table::System, "controlling_faction") => Fact::Within("factions_at"),
		(Table::System, "power" | "powers") => Fact::Within("power_at"),
		// The address gives the name of a system that has neither. Lists of states are
		// `NULL` if they are empty, and so is the count of a genus.
		(Table::System, "region" | "name")
		| (Table::SystemFaction, "active_states" | "pending_states" | "recovering_states")
		| (Table::BodySignal, "count") => Fact::Stated,
		_ => Fact::Value,
	}
}

/// SQL for whether the row `a` fills, changes or only refreshes the row `b`.
struct Comparison {
	filled: String,
	changed: String,
	refreshed: String,
}

impl Comparison {
	fn new(table: Table, keys: &[&str]) -> Self {
		// Only merging sets this one.
		let placed_at: &[_] = match table {
			Table::Station => &["placed_at"],
			_ => &[],
		};
		let (mut filled, mut changed, mut refreshed) = (Vec::new(), Vec::new(), Vec::new());
		for column in table.columns().iter().chain(placed_at) {
			if keys.contains(column) {
				continue;
			}
			let differs = format!("b.{column} IS DISTINCT FROM a.{column}");
			let appears = format!("(b.{column} IS NULL AND a.{column} IS NOT NULL)");
			let replaced = format!("(b.{column} IS NOT NULL AND {differs})");
			match fact(table, column) {
				Fact::Value => {
					filled.push(appears);
					changed.push(replaced);
				}
				Fact::Within(at) => {
					filled.push(format!("(b.{at} IS NULL AND {appears})"));
					changed.push(format!(
						"({differs} AND (b.{column} IS NOT NULL OR b.{at} IS NOT NULL))"
					));
				}
				Fact::Stated => changed.push(differs),
				Fact::Group => {
					filled.push(appears);
					refreshed.push(replaced);
				}
				Fact::Provenance => refreshed.push(differs),
			}
		}
		let any = |conditions: Vec<String>| {
			if conditions.is_empty() {
				"false".to_owned()
			} else {
				format!("({})", conditions.join("\n\t\tOR "))
			}
		};
		Self {
			filled: any(filled),
			changed: any(changed),
			refreshed: any(refreshed),
		}
	}
}

/// Rows of another table that say more about a thing.
struct Detail {
	table: Table,
	keys: &'static [&'static str],
	/// Selects the rows that a merge can touch. `$1` has the systems or stations.
	only: String,
	/// How the columns of the thing's key are called here.
	owner: &'static [&'static str],
	/// SQL for whether the rows that `k`, the thing before the merge, had were all.
	/// Then another row is a change, and otherwise it is a fact that was unknown.
	was_known: &'static str,
}

struct Entity {
	table: Table,
	keys: &'static [&'static str],
	details: Vec<Detail>,
}

/// The things whose groups of these kinds the merge replaces.
fn replaced(groups: &[Group]) -> String {
	let kinds: Vec<_> = groups
		.iter()
		.map(|&group| (group as i16).to_string())
		.collect();
	format!(
		"ANY (ARRAY(SELECT id FROM stage_group WHERE kind IN ({}) AND id = ANY ($1)))",
		kinds.join(", ")
	)
}

/// Every table that a dump writes to, except for those that the documentation
/// leaves out.
fn entities() -> [Entity; 3] {
	[
		Entity {
			table: Table::System,
			keys: &["address"],
			details: vec![
				Detail {
					table: Table::SystemFaction,
					keys: &["system_address", "faction_id"],
					only: format!("system_address = {}", replaced(&[Group::Factions])),
					owner: &["system_address"],
					was_known: "k.factions_at IS NOT NULL",
				},
				Detail {
					table: Table::SystemPower,
					keys: &["system_address", "power"],
					only: format!("system_address = {}", replaced(&[Group::Power])),
					owner: &["system_address"],
					was_known: "k.power_at IS NOT NULL",
				},
			],
		},
		Entity {
			table: Table::Body,
			keys: &["system_address", "body_id"],
			details: vec![
				Detail {
					table: Table::Ring,
					keys: &["system_address", "body_id", "ordinal"],
					only: "system_address = ANY ($1)".into(),
					owner: &["system_address", "body_id"],
					// A report never says that these are all.
					was_known: "false",
				},
				Detail {
					table: Table::BodySignal,
					keys: &["system_address", "body_id", "ring", "signal"],
					only: format!(
						"system_address = {}",
						replaced(&[Group::Signals, Group::Genera])
					),
					owner: &["system_address", "body_id"],
					was_known: "CASE WHEN coalesce(b.ring, a.ring) > 0 THEN r.signals_at
						WHEN coalesce(b.count, a.count) IS NULL THEN k.genera_at
						ELSE k.signals_at END IS NOT NULL",
				},
			],
		},
		Entity {
			table: Table::Station,
			keys: &["id"],
			details: vec![Detail {
				table: Table::Market,
				keys: &["station_id", "commodity_id"],
				only: format!("station_id = {}", replaced(&[Group::Market])),
				owner: &["station_id"],
				was_known: "k.market_at IS NOT NULL",
			}],
		},
	]
}

/// The statements for one kind of thing. `$1` has the systems or stations.
struct Statements {
	/// Copy the rows before a merge.
	copy: Vec<String>,
	/// Counts what the merge did to them.
	count: String,
}

static STATEMENTS: LazyLock<[Statements; 3]> = LazyLock::new(|| {
	entities().map(|entity| {
		let only = format!("{} = ANY ($1)", entity.keys[0]);
		let details = entity.details.iter();
		let tables = details.map(|detail| (detail.table, &detail.only));
		Statements {
			copy: std::iter::once((entity.table, &only))
				.chain(tables)
				.map(|(table, only)| {
					let name = table.name();
					format!("INSERT INTO before_{name} SELECT * FROM galaxy.{name} WHERE {only}")
				})
				.collect(),
			count: count(&entity, &only),
		}
	})
});

fn joined(keys: &[&str], condition: impl Fn(&str) -> String) -> String {
	keys.iter()
		.map(|key| condition(key))
		.collect::<Vec<_>>()
		.join(" AND ")
}

fn count(entity: &Entity, only: &str) -> String {
	let name = entity.table.name();
	let keys = entity.keys;
	let first = keys[0];
	let key_list = keys.join(", ");
	let Comparison {
		filled,
		changed,
		refreshed,
	} = Comparison::new(entity.table, keys);
	let mut parts = format!(
		"SELECT {own}, {filled} AS filled, {changed} AS changed, {refreshed} AS refreshed
		FROM before_{name} AS b JOIN (SELECT * FROM galaxy.{name} WHERE {only}) AS a ON {same}",
		own = keys
			.iter()
			.map(|key| format!("b.{key}"))
			.collect::<Vec<_>>()
			.join(", "),
		same = joined(keys, |key| format!("a.{key} = b.{key}")),
	);
	for detail in &entity.details {
		let table = detail.table.name();
		let Comparison {
			filled,
			changed,
			refreshed,
		} = Comparison::new(detail.table, detail.keys);
		let added = format!("b.{} IS NULL", detail.keys[0]);
		let removed = format!("a.{} IS NULL", detail.keys[0]);
		let own = keys
			.iter()
			.map(|key| format!("k.{key}"))
			.collect::<Vec<_>>()
			.join(", ");
		let owner = keys
			.iter()
			.zip(detail.owner)
			.map(|(key, here)| format!("k.{key} = coalesce(b.{here}, a.{here})"))
			.collect::<Vec<_>>()
			.join(" AND ");
		// The signals of a ring were known if the ring says so.
		let ring = match detail.table {
			Table::BodySignal => {
				"LEFT JOIN before_ring AS r ON r.system_address = coalesce(b.system_address, a.system_address)
				AND r.body_id = coalesce(b.body_id, a.body_id) AND r.ordinal = coalesce(b.ring, a.ring)"
			}
			_ => "",
		};
		let _ = write!(
			parts,
			"\n\tUNION ALL
			SELECT {own},
				CASE WHEN {added} THEN NOT ({was_known}) WHEN {removed} THEN false ELSE {filled} END,
				CASE WHEN {added} THEN ({was_known}) WHEN {removed} THEN true ELSE {changed} END,
				CASE WHEN {added} OR {removed} THEN false ELSE {refreshed} END
			FROM before_{table} AS b FULL JOIN (SELECT * FROM galaxy.{table} WHERE {only}) AS a ON {same}
			JOIN before_{name} AS k ON {owner} {ring}",
			was_known = detail.was_known,
			only = detail.only,
			same = joined(detail.keys, |key| format!("a.{key} = b.{key}")),
		);
	}
	format!(
		"WITH part AS (
			{parts}
		), whole AS (
			SELECT {key_list}, bool_or(filled) AS filled, bool_or(changed) AS changed,
				bool_or(refreshed) AS refreshed
			FROM part GROUP BY {key_list}
		), outcome AS (
			SELECT CASE WHEN a.{first} IS NULL THEN 'not stored' WHEN b.{first} IS NULL THEN 'new'
					WHEN w.changed THEN 'changed' WHEN w.filled THEN 'filled'
					WHEN w.refreshed THEN 'refreshed' ELSE 'unchanged' END AS name,
				coalesce(w.filled, false) AS filled
			FROM (SELECT DISTINCT {key_list} FROM stage_{name} WHERE {only}) AS s
			LEFT JOIN before_{name} AS b ON {before}
			LEFT JOIN (SELECT * FROM galaxy.{name} WHERE {only}) AS a ON {after}
			LEFT JOIN whole AS w ON {whole}
		)
		SELECT count(*), count(*) FILTER (WHERE name = 'new'), count(*) FILTER (WHERE name = 'changed'),
			count(*) FILTER (WHERE name = 'changed' AND filled), count(*) FILTER (WHERE name = 'filled'),
			count(*) FILTER (WHERE name = 'refreshed'), count(*) FILTER (WHERE name = 'unchanged'),
			count(*) FILTER (WHERE name = 'not stored')
		FROM outcome",
		before = joined(keys, |key| format!("b.{key} = s.{key}")),
		after = joined(keys, |key| format!("a.{key} = s.{key}")),
		whole = joined(keys, |key| format!("w.{key} = s.{key}")),
	)
}

/// Creates the temporary tables that only a measured merge needs.
pub(crate) fn create_copies() -> String {
	let mut sql = String::new();
	for entity in entities() {
		let details = entity.details.iter().map(|detail| detail.table);
		for table in std::iter::once(entity.table).chain(details) {
			let name = table.name();
			let _ = writeln!(
				sql,
				"CREATE TEMPORARY TABLE IF NOT EXISTS before_{name} ON COMMIT DELETE ROWS
				AS SELECT * FROM galaxy.{name} WITH NO DATA;"
			);
		}
	}
	sql
}

/// Counts what the merges of some lines do.
#[derive(Debug, Default)]
pub(crate) struct Measure {
	/// The line of each message that is being merged.
	pub lines: Vec<usize>,
	/// Lines whose merge is committed and counted. A batch with a fault is merged
	/// again in halves, and the second time finds nothing to do.
	counted: HashSet<usize>,
	pub total: Contribution,
}

impl Measure {
	/// The reports of a merge that are not counted yet.
	pub(crate) fn select(&self, messages: &[usize], reports: &[SystemReport]) -> Selection {
		let mut selection = Selection::default();
		for (&message, report) in messages.iter().zip(reports) {
			let line = self.lines.get(message).copied().unwrap_or(message);
			if self.counted.contains(&line) {
				continue;
			}
			selection.lines.push(line);
			selection.systems.push(report.address.to_i64());
			let stations = report.stations.iter().map(|station| station.id);
			selection.stations.extend(stations);
		}
		selection
	}

	/// Adds what a merge did, once it is committed.
	pub(crate) fn add(&mut self, selection: Selection, contribution: Contribution) {
		self.counted.extend(selection.lines);
		self.total += contribution;
	}
}

/// What one merge has to compare.
#[derive(Debug, Default)]
pub(crate) struct Selection {
	lines: Vec<usize>,
	systems: Vec<i64>,
	stations: Vec<i64>,
}

impl Selection {
	/// The IDs for the statements about systems, bodies and stations.
	fn ids(&self) -> [&Vec<i64>; 3] {
		[&self.systems, &self.systems, &self.stations]
	}

	/// Copies the rows that the merge can touch. `stage_group` must have only the
	/// groups that it replaces.
	pub(crate) async fn copy(&self, db: &mut PgConnection) -> Result<()> {
		// The cost that keeps the server from reading whole tables would make it
		// compile these statements every time.
		sqlx::raw_sql("SET LOCAL jit = off")
			.execute(&mut *db)
			.await?;
		for (statements, ids) in STATEMENTS.iter().zip(self.ids()) {
			if ids.is_empty() {
				continue;
			}
			for statement in &statements.copy {
				sqlx::query(statement.as_str())
					.bind(ids)
					.execute(&mut *db)
					.await
					.context("failed to copy the rows before a merge")?;
			}
		}
		Ok(())
	}

	/// Compares the rows with those before the merge.
	pub(crate) async fn compare(&self, db: &mut PgConnection) -> Result<Contribution> {
		let mut found = [Changes::default(); 3];
		for ((statements, ids), found) in STATEMENTS.iter().zip(self.ids()).zip(&mut found) {
			if ids.is_empty() {
				continue;
			}
			let counts: (i64, i64, i64, i64, i64, i64, i64, i64) =
				sqlx::query_as(statements.count.as_str())
					.bind(ids)
					.fetch_one(&mut *db)
					.await
					.context("failed to compare the rows after a merge")?;
			let (observed, new, changed, both, filled, refreshed, unchanged, not_stored) = counts;
			*found = Changes {
				observed: observed.cast_unsigned(),
				new: new.cast_unsigned(),
				changed: changed.cast_unsigned(),
				changed_and_filled: both.cast_unsigned(),
				filled: filled.cast_unsigned(),
				refreshed: refreshed.cast_unsigned(),
				unchanged: unchanged.cast_unsigned(),
				not_stored: not_stored.cast_unsigned(),
			};
		}
		let [systems, bodies, stations] = found;
		Ok(Contribution {
			systems,
			bodies,
			stations,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{merge, names::Names, rows::Batch};
	use edd_galaxy_model::spansh;
	use serde_json::json;

	const ADDRESS: i64 = 2_557_351_138_058;

	fn measured() -> Vec<Table> {
		let mut tables = Vec::new();
		for entity in entities() {
			tables.push(entity.table);
			tables.extend(entity.details.iter().map(|detail| detail.table));
		}
		tables
	}

	fn report(address: i64, stations: &[i64]) -> SystemReport {
		let stations: Vec<_> = stations.iter().map(|id| json!({"id": id})).collect();
		let record = json!({"id64": address, "date": "2026-01-01T00:00:00Z", "stations": stations});
		spansh::read(record.to_string().as_bytes()).unwrap()
	}

	#[test]
	fn the_first_statement_leaves_the_groups_that_are_replaced() {
		let (table, statement) = &merge::STATEMENTS[0];
		assert_eq!(*table, Table::Group);
		assert!(
			statement
				.trim_start()
				.starts_with("DELETE FROM stage_group")
		);
		let later = &merge::STATEMENTS[1..];
		assert!(
			later
				.iter()
				.all(|(_, sql)| !sql.contains("DELETE FROM stage_group"))
		);
	}

	#[test]
	fn a_time_or_a_source_is_no_fact() {
		for table in measured() {
			for column in table.columns() {
				let is_origin = column.ends_with("_at") || column.ends_with("source");
				assert_eq!(
					matches!(fact(table, column), Fact::Group | Fact::Provenance),
					is_origin || *column == "market_system",
					"{table:?} {column}"
				);
			}
		}
	}

	/// The documentation names the tables that are left out.
	#[test]
	fn every_table_that_a_dump_fills_is_measured() {
		let signals = json!({"signals": {"Biological": 1}, "genuses": ["Bacterium"]});
		let record = json!({
			"id64": ADDRESS, "name": "Example", "date": "2026-01-01T00:00:00Z",
			"coords": {"x": 1.0, "y": 2.0, "z": 3.0}, "population": 5, "unfamiliar": 1,
			"factions": [{"name": "Red"}], "powers": ["Aisling Duval"],
			"powerConflictProgress": [{"power": "Aisling Duval", "progress": 0.5}],
			"bodies": [{"id64": ADDRESS + (2 << 55), "bodyId": 2, "type": "Planet", "signals": signals,
				"rings": [{"name": "A Ring", "signals": signals}]}],
			"stations": [{"id": 1, "market": {"commodities": [{"symbol": "Gold"}]},
				"outfitting": {"modules": []}, "shipyard": {"ships": []}}],
		});
		let report = spansh::read(record.to_string().as_bytes()).unwrap();
		let mut batch = Batch::new();
		batch.add(&report, &Names::default());
		let filled: Vec<_> = Table::ALL
			.into_iter()
			.filter(|&table| batch.count(table) > 0)
			.collect();
		let measured = measured();
		for table in filled {
			assert!(
				measured.contains(&table) || matches!(table, Table::Group | Table::UnmappedFact),
				"{table:?}"
			);
		}
		// These need the ID of a faction, which only a database gives out.
		for table in measured {
			assert!(
				batch.count(table) > 0 || table == Table::SystemFaction,
				"{table:?}"
			);
		}
	}

	#[test]
	fn a_line_is_counted_once() {
		let mut measure = Measure {
			lines: vec![4, 7],
			..Measure::default()
		};
		let reports = [report(ADDRESS, &[1, 2]), report(ADDRESS + 1, &[3])];
		let first = measure.select(&[0], &reports[..1]);
		assert_eq!(
			(&first.lines[..], &first.stations[..]),
			(&[4][..], &[1, 2][..])
		);
		let one = Contribution {
			systems: Changes {
				observed: 1,
				new: 1,
				..Changes::default()
			},
			..Contribution::default()
		};
		measure.add(first, one);

		let second = measure.select(&[0, 1], &reports);
		assert_eq!(second.lines, [7]);
		assert_eq!(second.systems, [ADDRESS + 1]);
		assert_eq!(second.stations, [3]);
		measure.add(second, one);
		assert_eq!(measure.total.systems.new, 2);
		assert_eq!(measure.select(&[1], &reports[1..]).lines, [0_usize; 0]);
	}
}
